//! Dueño del layout de `compartidos/`: nombres seguros, reserva atómica,
//! enumeración única, miniaturas cacheadas, temporales y barrido por TTL.
//! Los handlers validan y traducen errores; este módulo toca el disco.

use std::{
    io,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
    time::{SystemTime, UNIX_EPOCH},
};
use crate::img::CompressOutcome;
use tokio::fs;

const IMAGE_EXT: [&str; 7] = ["jpg", "jpeg", "png", "webp", "bmp", "tif", "tiff"];
const INLINE_EXT: [&str; 15] = [
    "jpg", "jpeg", "png", "gif", "webp", "avif", "bmp", "svg", "mp4", "m4v", "mov", "webm", "mp3", "m4a", "pdf",
];

/// Prefijos de temporales: fuente única para los builders y la limpieza al arrancar.
const UPLOAD_TMP_PREFIX: &str = ".tmp-";
const ZIP_TMP_PREFIX: &str = ".zip-";

const IMAGE_KIND_EXT: [&str; 10] = ["jpg", "jpeg", "png", "gif", "webp", "avif", "bmp", "svg", "tif", "tiff"];
const VIDEO_EXT: [&str; 7] = ["mp4", "m4v", "mov", "webm", "mkv", "avi", "ogv"];
const AUDIO_EXT: [&str; 8] = ["mp3", "m4a", "wav", "ogg", "oga", "flac", "aac", "opus"];
const DOC_EXT: [&str; 15] = ["pdf", "doc", "docx", "xls", "xlsx", "ppt", "pptx", "txt", "md", "csv", "rtf", "pages", "numbers", "key", "json"];
const ARCHIVE_EXT: [&str; 8] = ["zip", "rar", "7z", "tar", "gz", "tgz", "bz2", "xz"];

fn ext_of(name: &str) -> String {
    name.rsplit_once('.').map(|x| x.1.to_ascii_lowercase()).unwrap_or_default()
}

/// Clasificación por extensión (minúscula, sin punto). Fuente única de verdad.
pub fn kind_of(name: &str) -> &'static str {
    let ext = ext_of(name);
    if IMAGE_KIND_EXT.contains(&ext.as_str()) {
        "image"
    } else if VIDEO_EXT.contains(&ext.as_str()) {
        "video"
    } else if AUDIO_EXT.contains(&ext.as_str()) {
        "audio"
    } else if DOC_EXT.contains(&ext.as_str()) {
        "doc"
    } else if ARCHIVE_EXT.contains(&ext.as_str()) {
        "archive"
    } else {
        "file"
    }
}

/// Hay miniatura solo para los formatos que sabemos decodificar y recomprimir.
pub fn has_thumb(name: &str) -> bool {
    IMAGE_EXT.contains(&ext_of(name).as_str())
}

pub fn is_inline(name: &str) -> bool {
    INLINE_EXT.contains(&ext_of(name).as_str())
}

fn mtime_ms(m: &std::fs::Metadata) -> u64 {
    m.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map_or(0, |d| d.as_millis() as u64)
}

/// Algunos clientes mandan el nombre en UTF-8 y se decodifica como Latin-1
/// ("fotÃ­o.jpg"). Si los bytes forman UTF-8 válido, se corrige.
fn repair(name: &str) -> String {
    if name.is_ascii() || !name.chars().all(|c| (c as u32) < 256) {
        return name.to_string();
    }
    let bytes: Vec<u8> = name.chars().map(|c| c as u8).collect();
    String::from_utf8(bytes).unwrap_or_else(|_| name.to_string())
}

/// Sanea un nombre subido: repara, quita ruta, reemplaza lo raro y recorta.
pub fn clean(name: &str) -> String {
    let name = repair(name);
    let base = name.rsplit(['/', '\\']).next().unwrap_or("");
    let s: String = base
        .chars()
        .map(|c| if c.is_alphanumeric() || " .-_()".contains(c) { c } else { '_' })
        .collect();
    let s = s.trim_matches(['.', ' ']);
    let (stem, ext) = s.rsplit_once('.').unwrap_or((s, ""));
    let mut stem: String = stem.chars().take(60).collect();
    let ext: String = ext.chars().take(10).collect();
    let up = stem.to_ascii_uppercase();
    if stem.is_empty() || ["CON", "PRN", "AUX", "NUL"].contains(&up.as_str()) {
        stem = format!("archivo {stem}").trim().to_string();
    }
    if ext.is_empty() { stem } else { format!("{stem}.{ext}") }
}

#[derive(Debug)]
pub enum StoreError {
    Invalid(String),
    NotFound(String),
    Io(io::Error),
}

/// única representación de un archivo compartido: viaja tal cual a la API (sin `path`).
#[derive(Debug, Clone, serde::Serialize)]
pub struct FileEntry {
    pub name: String,
    pub size: u64,
    pub time: u64,
    pub kind: &'static str,
    pub thumb: bool,
    #[serde(skip)]
    pub path: PathBuf,
}

impl FileEntry {
    pub fn new(name: String, path: PathBuf, size: u64, time: u64) -> Self {
        Self { kind: kind_of(&name), thumb: has_thumb(&name), name, path, size, time }
    }
}

/// Clave persistente: el QR/favorito sigue sirviendo tras reiniciar.
fn load_key(dir: &Path) -> io::Result<String> {
    let p = dir.join(".key");
    if let Ok(k) = std::fs::read_to_string(&p) {
        if k.len() == 16 && k.chars().all(|c| c.is_ascii_hexdigit()) {
            return Ok(k);
        }
    }
    let mut b = [0u8; 8];
    getrandom::fill(&mut b).map_err(|e| io::Error::other(e.to_string()))?;
    let k: String = b.iter().map(|x| format!("{x:02x}")).collect();
    std::fs::write(&p, &k)?;
    Ok(k)
}

pub struct Store {
    dir: PathBuf,
    seq: AtomicU64,
    key: String,
}

impl Store {
    /// Crea el directorio si falta y carga/crea la clave persistente.
    pub fn new(dir: PathBuf) -> io::Result<Self> {
        std::fs::create_dir_all(&dir)?;
        let key = load_key(&dir)?;
        Ok(Self { dir, seq: AtomicU64::new(0), key })
    }

    pub fn key(&self) -> &str {
        &self.key
    }

    fn next_seq(&self) -> u64 {
        self.seq.fetch_add(1, Ordering::Relaxed)
    }

    fn thumbs_dir(&self) -> PathBuf {
        self.dir.join(".thumbs")
    }

    /// Miniaturas cacheadas en disco: `<dir>/.thumbs/<nombre>.jpg`
    pub fn thumb_path(&self, name: &str) -> PathBuf {
        self.thumbs_dir().join(format!("{name}.jpg"))
    }

    pub fn upload_tmp_path(&self) -> PathBuf {
        self.dir.join(format!("{UPLOAD_TMP_PREFIX}{}", self.next_seq()))
    }

    fn thumb_tmp_path(&self) -> PathBuf {
        self.thumbs_dir().join(format!(".t-{}-{}", self.next_seq(), std::process::id()))
    }

    pub fn zip_tmp_path(&self, stamp: &str) -> PathBuf {
        self.dir.join(format!("{ZIP_TMP_PREFIX}{}-{stamp}.zip", self.next_seq()))
    }

    pub fn safe_path(&self, name: &str) -> Result<PathBuf, StoreError> {
        if name.is_empty() || name.starts_with('.') || name.contains(['/', '\\', ':']) || name.len() > 200 {
            return Err(StoreError::Invalid("nombre inválido".into()));
        }
        Ok(self.dir.join(name))
    }

    /// Publica un temporal ya subido: aplica el resultado de compresión,
    /// reserva el nombre definitivo, renombra y devuelve la entrada final.
    /// Ante cualquier falla no queda placeholder vacío ni temporal: se borran ambos.
    pub async fn publish(&self, tmp: &Path, name: &str, outcome: CompressOutcome) -> Result<FileEntry, StoreError> {
        let name = crate::img::final_name(name, &outcome);
        if let CompressOutcome::Compressed(bytes) = outcome {
            if let Err(e) = fs::write(tmp, bytes).await {
                let _ = fs::remove_file(tmp).await;
                return Err(StoreError::Io(e));
            }
        }
        let dest = match self.reserve(&name).await {
            Ok(d) => d,
            Err(e) => {
                let _ = fs::remove_file(tmp).await;
                return Err(StoreError::Io(e));
            }
        };
        // desde acá: si algo falla, borrar placeholder (y el temporal si quedó)
        let fail = |e: io::Error| async {
            let _ = fs::remove_file(&dest).await;
            let _ = fs::remove_file(tmp).await;
            StoreError::Io(e)
        };
        if let Err(e) = fs::rename(tmp, &dest).await {
            return Err(fail(e).await);
        }
        match fs::metadata(&dest).await {
            Ok(m) => {
                let final_name = dest.file_name().map_or_else(|| name.clone(), |n| n.to_string_lossy().into_owned());
                Ok(FileEntry::new(final_name, dest, m.len(), mtime_ms(&m)))
            }
            Err(e) => Err(fail(e).await),
        }
    }

    /// reserva nombre libre de forma atomica
    pub async fn reserve(&self, name: &str) -> io::Result<PathBuf> {
        let (stem, ext) = match name.rsplit_once('.') {
            Some((s, e)) => (s, format!(".{e}")),
            None => (name, String::new()),
        };
        for n in 1..10_000 {
            let file = if n == 1 { name.to_string() } else { format!("{stem} ({n}){ext}") };
            let path = self.dir.join(file);
            match fs::OpenOptions::new().write(true).create_new(true).open(&path).await {
                Ok(_) => return Ok(path),
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(e),
            }
        }
        Err(io::Error::other("demasiados duplicados"))
    }

    /// Enumeración única del directorio: omite ocultos y no-archivos.
    pub async fn list(&self) -> io::Result<Vec<FileEntry>> {
        let mut rd = fs::read_dir(&self.dir).await?;
        let mut out = Vec::new();
        while let Some(e) = rd.next_entry().await? {
            let name = e.file_name().to_string_lossy().into_owned();
            let Ok(m) = e.metadata().await else { continue };
            if name.starts_with('.') || !m.is_file() {
                continue;
            }
            out.push(FileEntry {
                kind: kind_of(&name),
                thumb: has_thumb(&name),
                time: mtime_ms(&m),
                path: e.path(),
                size: m.len(),
                name,
            });
        }
        Ok(out)
    }

    /// Entradas para `names`, en el orden pedido y sin repetir: una sola
    /// enumeración; los que no existen o son directorios quedan afuera,
    /// los de tamaño cero entran.
    pub async fn entries_for(&self, names: &[String]) -> Result<Vec<FileEntry>, StoreError> {
        let mut wanted: Vec<String> = Vec::new();
        for n in names {
            self.safe_path(n)?;
            if !wanted.contains(n) {
                wanted.push(n.clone());
            }
        }
        let mut by_name: std::collections::HashMap<String, FileEntry> = self
            .list()
            .await
            .map_err(StoreError::Io)?
            .into_iter()
            .map(|e| (e.name.clone(), e))
            .collect();
        Ok(wanted.iter().filter_map(|n| by_name.remove(n)).collect())
    }

    /// Borra archivo + su miniatura.
    pub async fn remove(&self, name: &str) -> Result<(), StoreError> {
        let path = self.safe_path(name)?;
        match fs::remove_file(&path).await {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Err(StoreError::NotFound("no existe".into())),
            Err(e) => return Err(StoreError::Io(e)),
        }
        let _ = fs::remove_file(self.thumb_path(name)).await;
        Ok(())
    }

    /// Miniatura cacheada solo si es al menos tan nueva como el original.
    pub async fn cached_thumb(&self, name: &str, src_modified: Option<SystemTime>) -> Option<Vec<u8>> {
        let cached = self.thumb_path(name);
        let fresh = match (fs::metadata(&cached).await, src_modified) {
            (Ok(cm), Some(sm)) => cm.modified().map(|c| c >= sm).unwrap_or(false),
            _ => false,
        };
        if fresh { fs::read(&cached).await.ok() } else { None }
    }

    /// Guarda la miniatura de forma atómica (tmp + rename); a mejor esfuerzo.
    pub async fn write_thumb_cache(&self, name: &str, data: &[u8]) {
        let dir = self.thumbs_dir();
        let _ = fs::create_dir_all(&dir).await;
        let tmp = self.thumb_tmp_path();
        if fs::write(&tmp, data).await.is_ok() && fs::rename(&tmp, self.thumb_path(name)).await.is_err() {
            let _ = fs::remove_file(&tmp).await;
        }
    }

    /// Una pasada de expiración: archivos viejos (+ su miniatura) y huérfanas.
    /// Los ocultos no se tocan.
    pub fn sweep(&self, ttl_secs: u64, now: SystemTime) -> (u32, u32) {
        let dir = &self.dir;
        let (mut files, mut thumbs) = (0u32, 0u32);
        if let Ok(rd) = std::fs::read_dir(dir) {
            for e in rd.flatten() {
                let name = e.file_name().to_string_lossy().into_owned();
                if name.starts_with('.') {
                    continue;
                }
                let Ok(m) = e.metadata() else { continue };
                if !m.is_file() {
                    continue;
                }
                let old = m
                    .modified()
                    .ok()
                    .and_then(|t| now.duration_since(t).ok())
                    .is_some_and(|age| age.as_secs() >= ttl_secs);
                if old && std::fs::remove_file(e.path()).is_ok() {
                    let _ = std::fs::remove_file(self.thumb_path(&name));
                    files += 1;
                }
            }
        }
        if let Ok(rd) = std::fs::read_dir(self.thumbs_dir()) {
            for e in rd.flatten() {
                let tname = e.file_name().to_string_lossy().into_owned();
                let src = tname.strip_suffix(".jpg").unwrap_or(&tname);
                if !dir.join(src).exists() && std::fs::remove_file(e.path()).is_ok() {
                    thumbs += 1;
                }
            }
        }
        (files, thumbs)
    }

    /// Restos de una sesión cortada: temporales del arranque anterior.
    pub fn cleanup_startup(&self) {
        if let Ok(rd) = std::fs::read_dir(&self.dir) {
            for e in rd.flatten() {
                let n = e.file_name().to_string_lossy().into_owned();
                if n.starts_with(UPLOAD_TMP_PREFIX) || n.starts_with(ZIP_TMP_PREFIX) {
                    let _ = std::fs::remove_file(e.path());
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering as AOrd};
    use std::time::Duration;

    static N: AtomicUsize = AtomicUsize::new(0);

    struct TestDir(PathBuf);
    impl TestDir {
        fn new() -> Self {
            let p = std::env::temp_dir().join(format!("cueva-store-{}-{}", std::process::id(), N.fetch_add(1, AOrd::Relaxed)));
            std::fs::create_dir_all(&p).unwrap();
            Self(p)
        }
        fn path(&self) -> &Path {
            &self.0
        }
    }
    impl Drop for TestDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn kind_table() {
        for e in ["jpg", "jpeg", "png", "gif", "webp", "avif", "bmp", "svg", "tif", "tiff"] {
            assert_eq!(kind_of(&format!("x.{e}")), "image", "{e}");
        }
        for e in ["mp4", "m4v", "mov", "webm", "mkv", "avi", "ogv"] {
            assert_eq!(kind_of(&format!("x.{e}")), "video", "{e}");
        }
        for e in ["mp3", "m4a", "wav", "ogg", "oga", "flac", "aac", "opus"] {
            assert_eq!(kind_of(&format!("x.{e}")), "audio", "{e}");
        }
        for e in ["pdf", "doc", "docx", "xls", "xlsx", "ppt", "pptx", "txt", "md", "csv", "rtf", "pages", "numbers", "key", "json"] {
            assert_eq!(kind_of(&format!("x.{e}")), "doc", "{e}");
        }
        for e in ["zip", "rar", "7z", "tar", "gz", "tgz", "bz2", "xz"] {
            assert_eq!(kind_of(&format!("x.{e}")), "archive", "{e}");
        }
        assert_eq!(kind_of("x.xyz"), "file");
        assert_eq!(kind_of("sin-ext"), "file");
        assert_eq!(kind_of("FOTO.JPG"), "image");
        // thumb: subconjunto estricto de image
        assert!(!has_thumb("x.gif"));
        assert!(!has_thumb("x.svg"));
        assert!(!has_thumb("x.avif"));
        assert!(has_thumb("x.tif"));
        assert!(has_thumb("x.jpg"));
        assert!(!has_thumb("x.mp4"));
    }

    #[test]
    fn clean_repairs_and_sanitizes() {
        assert_eq!(clean("fotÃ­o.jpg"), "fotío.jpg");
        assert_eq!(clean("../../evil.sh"), "evil.sh");
        assert_eq!(clean("CON.jpg"), "archivo CON.jpg");
        assert_eq!(clean(".hidden"), "hidden");
    }

    #[test]
    fn safe_path_rejects_bad_names() {
        let d = TestDir::new();
        let s = Store::new(d.path().to_path_buf()).unwrap();
        assert!(s.safe_path("foto.jpg").is_ok());
        for bad in ["", ".oculto", "a/b.jpg", "a\\b.jpg", "C:x.jpg", ".."] {
            assert!(s.safe_path(bad).is_err(), "{bad:?}");
        }
        assert!(s.safe_path(&"x".repeat(201)).is_err());
    }

    #[tokio::test]
    async fn reserve_dedupes() {
        let d = TestDir::new();
        let s = Store::new(d.path().to_path_buf()).unwrap();
        let p1 = s.reserve("a.txt").await.unwrap();
        let p2 = s.reserve("a.txt").await.unwrap();
        let p3 = s.reserve("sin-ext").await.unwrap();
        let p4 = s.reserve("sin-ext").await.unwrap();
        assert_eq!(p1.file_name().unwrap(), "a.txt");
        assert_eq!(p2.file_name().unwrap(), "a (2).txt");
        assert_eq!(p3.file_name().unwrap(), "sin-ext");
        assert_eq!(p4.file_name().unwrap(), "sin-ext (2)");
    }

    #[tokio::test]
    async fn list_skips_hidden_and_dirs() {
        let d = TestDir::new();
        std::fs::write(d.path().join("foto.jpg"), b"12345").unwrap();
        std::fs::write(d.path().join("nota.txt"), b"hola").unwrap();
        std::fs::write(d.path().join(".oculto"), b"x").unwrap();
        std::fs::create_dir_all(d.path().join("sub")).unwrap();
        std::fs::write(d.path().join("sub/interno.txt"), b"x").unwrap();
        let s = Store::new(d.path().to_path_buf()).unwrap();
        let mut entries = s.list().await.unwrap();
        entries.sort_by(|a, b| a.name.cmp(&b.name));
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].name, "foto.jpg");
        assert_eq!((entries[0].kind, entries[0].thumb, entries[0].size), ("image", true, 5));
        assert_eq!((entries[1].kind, entries[1].thumb), ("doc", false));
    }

    #[test]
    fn sweep_expires_orphans_and_spares_hidden() {
        let d = TestDir::new();
        let dir = d.path();
        std::fs::write(dir.join("viejo.txt"), b"datos").unwrap();
        std::fs::write(dir.join(".oculto"), b"x").unwrap();
        std::fs::create_dir_all(dir.join(".thumbs")).unwrap();
        std::fs::write(dir.join(".thumbs/viejo.txt.jpg"), b"t").unwrap();
        std::fs::write(dir.join(".thumbs/huerfana.jpg"), b"t").unwrap();
        let mtime = std::fs::metadata(dir.join("viejo.txt")).unwrap().modified().unwrap();
        let ttl = 86_400;
        let s = Store::new(dir.to_path_buf()).unwrap();

        // antes de vencer: conserva todo salvo la miniatura huérfana
        let (f, t) = s.sweep(ttl, mtime);
        assert_eq!((f, t), (0, 1));
        assert!(dir.join("viejo.txt").exists());
        assert!(dir.join(".thumbs/viejo.txt.jpg").exists());
        assert!(!dir.join(".thumbs/huerfana.jpg").exists());

        // ya vencido: borra archivo + su miniatura; el oculto queda intacto
        let (f, t) = s.sweep(ttl, mtime + Duration::from_secs(ttl));
        assert_eq!((f, t), (1, 0));
        assert!(!dir.join("viejo.txt").exists());
        assert!(!dir.join(".thumbs/viejo.txt.jpg").exists());
        assert!(dir.join(".oculto").exists());
    }

    #[test]
    fn startup_cleanup_only_temps() {
        let d = TestDir::new();
        for n in [".tmp-1", ".zip-2-20240101.zip", "keep.txt", ".key"] {
            std::fs::write(d.path().join(n), b"x").unwrap();
        }
        Store::new(d.path().to_path_buf()).unwrap().cleanup_startup();
        assert!(!d.path().join(".tmp-1").exists());
        assert!(!d.path().join(".zip-2-20240101.zip").exists());
        assert!(d.path().join("keep.txt").exists());
        assert!(d.path().join(".key").exists());
    }

    #[tokio::test]
    async fn publish_failure_leaves_no_placeholder() {
        let d = TestDir::new();
        let s = Store::new(d.path().to_path_buf()).unwrap();
        let missing = d.path().join(".tmp-999");
        assert!(s.publish(&missing, "nota.txt", CompressOutcome::KeepOriginal).await.is_err());
        assert!(!d.path().join("nota.txt").exists());
        // publicación sana: entra tal cual
        let tmp = d.path().join(".tmp-1");
        std::fs::write(&tmp, b"hola").unwrap();
        let e = s.publish(&tmp, "nota.txt", CompressOutcome::KeepOriginal).await.unwrap();
        assert_eq!((e.name.as_str(), e.size, e.kind, e.thumb), ("nota.txt", 4, "doc", false));
        assert_eq!(std::fs::read(&e.path).unwrap(), b"hola");
        // con bytes comprimidos: renombra a .jpg
        let tmp2 = d.path().join(".tmp-2");
        std::fs::write(&tmp2, b"png").unwrap();
        let e2 = s.publish(&tmp2, "foto.png", CompressOutcome::Compressed(b"\xff\xd8jpeg".to_vec())).await.unwrap();
        assert_eq!(e2.name, "foto.jpg");
        assert_eq!(std::fs::read(&e2.path).unwrap(), b"\xff\xd8jpeg");
    }

    #[test]
    fn key_created_and_reused() {
        let d = TestDir::new();
        let nested = d.path().join("sub/dir");
        let s1 = Store::new(nested.clone()).unwrap();
        assert!(nested.is_dir());
        assert_eq!(s1.key().len(), 16);
        assert!(s1.key().chars().all(|c| c.is_ascii_hexdigit()));
        assert!(nested.join(".key").exists());
        let s2 = Store::new(nested).unwrap();
        assert_eq!(s1.key(), s2.key());
    }

    #[tokio::test]
    async fn thumb_cache_roundtrip_and_remove() {
        let d = TestDir::new();
        let s = Store::new(d.path().to_path_buf()).unwrap();
        std::fs::write(d.path().join("foto.jpg"), b"orig").unwrap();
        let modified = std::fs::metadata(d.path().join("foto.jpg")).unwrap().modified().ok();
        assert!(s.cached_thumb("foto.jpg", modified).await.is_none());
        s.write_thumb_cache("foto.jpg", b"mini").await;
        // la miniatura puede quedar con la misma fecha que el original: alcanza (>=)
        assert_eq!(s.cached_thumb("foto.jpg", modified).await.as_deref(), Some(&b"mini"[..]));
        s.remove("foto.jpg").await.unwrap();
        assert!(!d.path().join("foto.jpg").exists());
        assert!(!s.thumb_path("foto.jpg").exists());
        assert!(matches!(s.remove("foto.jpg").await, Err(StoreError::NotFound(_))));
        assert!(matches!(s.remove(".oculto").await, Err(StoreError::Invalid(_))));
    }
}
