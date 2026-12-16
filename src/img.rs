//! Pipeline único de imagen: decodifica, orienta, aplana, achica y codifica.
//! Los entry points async absorben Semaphore + spawn_blocking + permiso;
//! el caller solo decide qué hacer con el resultado.

use anyhow::Result;
use image::{imageops::FilterType, metadata::Orientation, DynamicImage, ImageDecoder, ImageReader, Limits, Rgb, RgbImage};
use jpeg_encoder::{ColorType, Encoder, SamplingFactor};
use std::{
    io,
    path::{Path, PathBuf},
    sync::{Arc, LazyLock},
};
use tokio::sync::Semaphore;

const MAX_SIDE: u32 = 2560;
const QUALITY: u8 = 85;
const THUMB_QUALITY: u8 = 80;
/// Lado mayor de la miniatura de grilla (único lugar donde vive este número).
pub(crate) const THUMB_MAX_SIDE: u32 = 640;

/// Semáforo de trabajos de imagen, creado una sola vez para todo el proceso.
fn gate() -> Arc<Semaphore> {
    static GATE: LazyLock<Arc<Semaphore>> = LazyLock::new(|| {
        Arc::new(Semaphore::new(
            std::thread::available_parallelism().map_or(2, |n| n.get()).clamp(2, 4),
        ))
    });
    GATE.clone()
}

struct Encoded {
    bytes: Vec<u8>,
    resized: bool,
    is_jpeg: bool,
    orient: Orientation,
}

/// Decodifica con límites, corrige orientación, achica si hace falta,
/// aplana sobre blanco y codifica JPEG progresivo.
fn process(src: &Path, max_side: u32, filter: FilterType, quality: u8, keep_icc: bool) -> Result<Encoded> {
    let mut reader = ImageReader::open(src)?.with_guessed_format()?;
    let is_jpeg = reader.format() == Some(image::ImageFormat::Jpeg);
    let mut limits = Limits::default();
    limits.max_alloc = Some(512 << 20);
    reader.limits(limits);

    let mut dec = reader.into_decoder()?;
    let orient = dec.orientation().unwrap_or(Orientation::NoTransforms);
    // perfil de color (iPhone Display P3): sin esto colores salen lavados
    let icc = if keep_icc {
        dec.icc_profile()
            .ok()
            .flatten()
            .filter(|p| p.get(16..20) == Some(&b"RGB "[..]))
    } else {
        None
    };
    let mut img = DynamicImage::from_decoder(dec)?;
    img.apply_orientation(orient);

    let resized = img.width().max(img.height()) > max_side;
    if resized {
        img = img.resize(max_side, max_side, filter);
    }
    let rgb = flatten(img);

    let mut out = Vec::new();
    let mut enc = Encoder::new(&mut out, quality);
    enc.set_progressive(true);
    enc.set_optimized_huffman_tables(true);
    enc.set_sampling_factor(SamplingFactor::F_2_2);
    if let Some(p) = &icc {
        enc.add_icc_profile(p)?;
    }
    enc.encode(&rgb, rgb.width() as u16, rgb.height() as u16, ColorType::Rgb)?;
    Ok(Encoded { bytes: out, resized, is_jpeg, orient })
}

/// ¿Guardar el original tal cual? Solo un JPEG ya óptimo: sin achicar,
/// sin rotación pendiente y no más grande que el original.
fn should_keep(is_jpeg: bool, resized: bool, orient: Orientation, encoded_len: u64, src_len: u64) -> bool {
    is_jpeg && !resized && orient == Orientation::NoTransforms && encoded_len >= src_len
}

/// None = el original ya es mejor, guardar tal cual.
fn compress(src: &Path) -> Result<Option<Vec<u8>>> {
    let e = process(src, MAX_SIDE, FilterType::Lanczos3, QUALITY, true)?;
    let keep = should_keep(e.is_jpeg, e.resized, e.orient, e.bytes.len() as u64, std::fs::metadata(src)?.len());
    Ok((!keep).then_some(e.bytes))
}

/// Miniatura para la grilla: JPEG listo para mandar.
fn thumbnail(src: &Path) -> Result<Vec<u8>> {
    Ok(process(src, THUMB_MAX_SIDE, FilterType::Triangle, THUMB_QUALITY, false)?.bytes)
}

#[derive(Debug)]
pub enum CompressOutcome {
    /// Reemplazar el temporal con estos bytes JPEG (y renombrar a .jpg).
    Compressed(Vec<u8>),
    /// Guardar el original tal cual: ya era mejor.
    KeepOriginal,
    /// No se pudo decodificar: guardar el original tal cual.
    Undecodable,
}

/// Nombre final según el resultado: solo lo comprimido pasa a `.jpg`.
pub fn final_name(name: &str, outcome: &CompressOutcome) -> String {
    match outcome {
        CompressOutcome::Compressed(_) => {
            format!("{}.jpg", name.rsplit_once('.').map_or(name, |x| x.0))
        }
        CompressOutcome::KeepOriginal | CompressOutcome::Undecodable => name.to_string(),
    }
}

/// Error de miniatura: inde­codificable (415) o de E/S (500).
#[derive(Debug)]
pub enum ThumbError {
    Undecodable,
    Io(io::Error),
}

impl std::fmt::Display for ThumbError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ThumbError::Undecodable => write!(f, "no es una imagen"),
            ThumbError::Io(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for ThumbError {}

fn thumb_classify(e: anyhow::Error) -> ThumbError {
    match e.downcast_ref::<image::ImageError>() {
        Some(image::ImageError::IoError(io)) if io.kind() != io::ErrorKind::InvalidData => {
            ThumbError::Io(io::Error::new(io.kind(), io.to_string()))
        }
        Some(_) => ThumbError::Undecodable,
        None => ThumbError::Io(io::Error::other(e.to_string())),
    }
}

/// Comprime con el semáforo de trabajos tomado internamente.
/// Error solo si no se pudo esperar el permiso o el hilo de bloqueo falló;
/// una imagen inde­codificable se loguea y devuelve Undecodable.
pub async fn compress_with(src: &Path) -> Result<CompressOutcome> {
    let gate = gate();
    let _permit = gate.acquire().await?;
    let p: PathBuf = src.to_path_buf();
    match tokio::task::spawn_blocking(move || compress(&p)).await {
        Ok(Ok(Some(jpg))) => Ok(CompressOutcome::Compressed(jpg)),
        Ok(Ok(None)) => Ok(CompressOutcome::KeepOriginal),
        Ok(Err(e)) => {
            eprintln!("no comprime {}: {e}", src.display());
            Ok(CompressOutcome::Undecodable)
        }
        Err(e) => Err(anyhow::anyhow!(e)),
    }
}

/// Miniatura con el semáforo de trabajos tomado internamente.
pub async fn thumbnail_with(src: &Path) -> Result<Vec<u8>, ThumbError> {
    let gate = gate();
    let _permit = gate
        .acquire()
        .await
        .map_err(|e| ThumbError::Io(io::Error::other(e.to_string())))?;
    let p: PathBuf = src.to_path_buf();
    let joined = tokio::task::spawn_blocking(move || thumbnail(&p).map_err(thumb_classify)).await;
    match joined {
        Ok(r) => r,
        Err(e) => Err(ThumbError::Io(io::Error::other(e.to_string()))),
    }
}

fn flatten(img: DynamicImage) -> RgbImage {
    if !img.color().has_alpha() {
        return img.into_rgb8();
    }
    let rgba = img.into_rgba8();
    RgbImage::from_fn(rgba.width(), rgba.height(), |x, y| {
        let [r, g, b, a] = rgba.get_pixel(x, y).0;
        let mix = |c: u8| ((c as u32 * a as u32 + 255 * (255 - a as u32) + 127) / 255) as u8;
        Rgb([mix(r), mix(g), mix(b)])
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;
    use std::sync::atomic::{AtomicUsize, Ordering as AOrd};

    static N: AtomicUsize = AtomicUsize::new(0);

    struct TestDir(PathBuf);
    impl TestDir {
        fn new() -> Self {
            let p = std::env::temp_dir().join(format!("cueva-img-{}-{}", std::process::id(), N.fetch_add(1, AOrd::Relaxed)));
            std::fs::create_dir_all(&p).unwrap();
            Self(p)
        }
    }
    impl Drop for TestDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn make_png(dir: &Path, name: &str, w: u32, h: u32) -> PathBuf {
        let buf = RgbImage::from_fn(w, h, |x, y| Rgb([(x % 256) as u8, (y % 256) as u8, 128]));
        let p = dir.join(name);
        DynamicImage::ImageRgb8(buf).save(&p).unwrap();
        p
    }

    fn dims(bytes: &[u8]) -> (u32, u32) {
        ImageReader::new(Cursor::new(bytes)).with_guessed_format().unwrap().into_dimensions().unwrap()
    }

    #[test]
    fn keep_predicate_only_optimal_jpeg() {
        use Orientation::*;
        // JPEG óptimo: sin achicar, sin rotar, codificado no menor
        assert!(should_keep(true, false, NoTransforms, 100, 100));
        assert!(should_keep(true, false, NoTransforms, 150, 100));
        // todo lo demás recomprime
        assert!(!should_keep(false, false, NoTransforms, 150, 100), "no-JPEG no se conserva");
        assert!(!should_keep(true, true, NoTransforms, 150, 100), "achicado no se conserva");
        assert!(!should_keep(true, false, Rotate90, 150, 100), "con rotación no se conserva");
        assert!(!should_keep(true, false, NoTransforms, 50, 100), "codificado menor conviene");
    }

    #[tokio::test]
    async fn thumbnail_downscales_to_thumb_side() {
        let d = TestDir::new();
        let src = make_png(&d.0, "grande.png", 800, 400);
        let bytes = thumbnail_with(&src).await.unwrap();
        assert_eq!(&bytes[..2], b"\xFF\xD8");
        assert_eq!(dims(&bytes), (THUMB_MAX_SIDE, THUMB_MAX_SIDE / 2));
    }

    #[tokio::test]
    async fn compress_png_yields_jpeg() {
        let d = TestDir::new();
        let src = make_png(&d.0, "foto.png", 50, 40);
        match compress_with(&src).await.unwrap() {
            CompressOutcome::Compressed(bytes) => {
                assert_eq!(&bytes[..2], b"\xFF\xD8");
                assert_eq!(dims(&bytes), (50, 40));
            }
            other => panic!("un PNG siempre se recomprime a JPEG: {other:?}"),
        }
        assert!(matches!(compress(&src).unwrap(), Some(_)));
        // el nombre final solo cambia para lo comprimido
        let c = CompressOutcome::Compressed(Vec::new());
        assert_eq!(final_name("foto.png", &c), "foto.jpg");
        assert_eq!(final_name("foto.png", &CompressOutcome::KeepOriginal), "foto.png");
        assert_eq!(final_name("foto.png", &CompressOutcome::Undecodable), "foto.png");
    }

    #[tokio::test]
    async fn corrupt_file_keeps_original_and_thumb_errors() {
        let d = TestDir::new();
        let src = d.0.join("roto.jpg");
        std::fs::write(&src, b"esto no es una imagen").unwrap();
        assert!(matches!(compress_with(&src).await.unwrap(), CompressOutcome::Undecodable));
        assert!(matches!(thumbnail_with(&src).await, Err(ThumbError::Undecodable)));
        assert!(compress(&src).is_err());
    }
}
