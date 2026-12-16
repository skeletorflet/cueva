//! Materializa el ZIP de un lote en un temporal dentro del directorio:
//! selección explícita o todos, límites de nombres/tamaño una sola vez,
//! escritura vía zipstore y limpieza diferida del temporal.

use crate::{
    store::{FileEntry, Store, StoreError},
    zipstore,
};
use std::{
    io,
    path::PathBuf,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::fs;

pub const MAX_NAMES: usize = 500;
pub const MAX_TOTAL_BYTES: u64 = 4 * 1024 * 1024 * 1024;
/// El temporal tiene que vivir hasta que termine la descarga.
pub const CLEANUP_SECS: u64 = 900;

pub enum Selection {
    Explicit(Vec<String>),
    All,
}

pub struct Prepared {
    pub path: PathBuf,
    /// Nombre de descarga (`cueva-{stamp}.zip` o `cueva-{n}-archivos-{stamp}.zip`).
    pub zip_name: String,
}

/// Suma los tamaños y rechaza el lote si supera el máximo.
fn check_totals(sizes: impl IntoIterator<Item = u64>) -> Result<u64, PrepError> {
    let mut total: u64 = 0;
    for s in sizes {
        total = total.checked_add(s).ok_or(PrepError::TooLarge)?;
        if total > MAX_TOTAL_BYTES {
            return Err(PrepError::TooLarge);
        }
    }
    Ok(total)
}

#[derive(Debug)]
pub enum PrepError {
    TooMany,
    Empty,
    TooLarge,
    Invalid(String),
    Io(io::Error),
}

impl From<io::Error> for PrepError {
    fn from(e: io::Error) -> Self {
        PrepError::Io(e)
    }
}

pub async fn prepare(store: &Store, selection: Selection) -> Result<Prepared, PrepError> {
    let all = matches!(selection, Selection::All);
    let entries: Vec<FileEntry> = match selection {
        Selection::Explicit(names) => {
            if names.len() > MAX_NAMES {
                return Err(PrepError::TooMany);
            }
            store.entries_for(&names).await.map_err(|e| match e {
                StoreError::Invalid(m) | StoreError::NotFound(m) => PrepError::Invalid(m),
                StoreError::Io(io) => PrepError::Io(io),
            })?
        }
        Selection::All => {
            let mut v: Vec<FileEntry> = store.list().await?.into_iter().filter(|e| e.size > 0).collect();
            v.sort_by(|a, b| a.name.cmp(&b.name));
            v
        }
    };
    if entries.is_empty() {
        return Err(PrepError::Empty);
    }
    check_totals(entries.iter().map(|e| e.size))?;
    let count = entries.len();

    let stamp = zipstore::stamp(SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs()));
    let zip_name = if all {
        format!("cueva-{stamp}.zip")
    } else {
        format!("cueva-{count}-archivos-{stamp}.zip")
    };
    let tmp = store.zip_tmp_path(&stamp);
    let tmp_task = tmp.clone();
    // tamaño y fecha salen de la entrada ya enumerada: abrir es lo único que queda
    let files: Vec<(String, PathBuf, u64, SystemTime)> = entries
        .into_iter()
        .map(|e| (e.name, e.path, e.size, UNIX_EPOCH + Duration::from_millis(e.time)))
        .collect();
    let written = tokio::task::spawn_blocking(move || -> io::Result<()> {
        let out = io::BufWriter::with_capacity(256 * 1024, std::fs::File::create(&tmp_task)?);
        let mut z = zipstore::Writer::new(out);
        for (name, path, size, mtime) in files {
            let mut f = std::fs::File::open(&path)?;
            z.add(&name, &mut f, size, Some(mtime))?;
        }
        z.finish()?.into_inner().map_err(|e| e.into_error())?.sync_all()?;
        Ok(())
    })
    .await;
    match written {
        Ok(Ok(())) => {}
        Ok(Err(e)) => {
            let _ = fs::remove_file(&tmp).await;
            return Err(PrepError::Io(e));
        }
        Err(e) => {
            let _ = fs::remove_file(&tmp).await;
            return Err(PrepError::Io(io::Error::other(e.to_string())));
        }
    }

    let cleanup = tmp.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_secs(CLEANUP_SECS)).await;
        let _ = fs::remove_file(cleanup).await;
    });

    Ok(Prepared { path: tmp, zip_name })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;
    use std::sync::atomic::{AtomicUsize, Ordering as AOrd};

    static N: AtomicUsize = AtomicUsize::new(0);

    struct TestDir(PathBuf);
    impl TestDir {
        fn new() -> Self {
            let p = std::env::temp_dir().join(format!("cueva-zip-{}-{}", std::process::id(), N.fetch_add(1, AOrd::Relaxed)));
            std::fs::create_dir_all(&p).unwrap();
            Self(p)
        }
        fn path(&self) -> &Path {
            &self.0
        }
        fn write(&self, name: &str, data: &[u8]) {
            std::fs::write(self.0.join(name), data).unwrap();
        }
    }
    impl Drop for TestDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn assert_zip(bytes: &[u8]) {
        assert!(bytes.len() > 22, "zip vacío");
        assert_eq!(&bytes[..4], b"PK\x03\x04");
        assert!(bytes.windows(4).any(|w| w == b"PK\x05\x06"), "sin EOCD");
    }

    #[tokio::test]
    async fn explicit_selection() {
        let d = TestDir::new();
        d.write("a.txt", b"hola a");
        d.write("b.txt", b"hola b");
        let store = Store::new(d.path().to_path_buf()).unwrap();
        let prep = prepare(&store, Selection::Explicit(vec!["a.txt".into()])).await.unwrap();
        assert!(prep.zip_name.starts_with("cueva-1-archivos-"), "{}", prep.zip_name);
        assert!(prep.path.exists());
        let bytes = std::fs::read(&prep.path).unwrap();
        assert_zip(&bytes);
        assert!(bytes.windows(5).any(|w| w == b"a.txt"));
        assert!(!bytes.windows(5).any(|w| w == b"b.txt"));
    }

    #[tokio::test]
    async fn all_mode_skips_empty_and_hidden() {
        let d = TestDir::new();
        d.write("a.txt", b"hola a");
        d.write("b.txt", b"hola b");
        d.write("vacio.txt", b"");
        d.write(".oculto", b"x");
        let store = Store::new(d.path().to_path_buf()).unwrap();
        let prep = prepare(&store, Selection::All).await.unwrap();
        assert!(prep.zip_name.starts_with("cueva-"), "{}", prep.zip_name);
        assert!(!prep.zip_name.contains("archivos"), "{}", prep.zip_name);
        let bytes = std::fs::read(&prep.path).unwrap();
        assert_zip(&bytes);
        assert!(!bytes.windows(6).any(|w| w == b".oculto"));
    }

    #[tokio::test]
    async fn explicit_missing_names_are_skipped() {
        let d = TestDir::new();
        d.write("presente.txt", b"hola");
        let store = Store::new(d.path().to_path_buf()).unwrap();
        let prep = prepare(&store, Selection::Explicit(vec!["presente.txt".into(), "no-existe.txt".into()]))
            .await
            .unwrap();
        assert!(prep.zip_name.starts_with("cueva-1-archivos-"), "{}", prep.zip_name);
        assert_zip(&std::fs::read(&prep.path).unwrap());
    }

    #[tokio::test]
    async fn empty_selection_is_error() {
        let d = TestDir::new();
        let store = Store::new(d.path().to_path_buf()).unwrap();
        assert!(matches!(prepare(&store, Selection::All).await, Err(PrepError::Empty)));
        assert!(matches!(
            prepare(&store, Selection::Explicit(vec!["no.txt".into()])).await,
            Err(PrepError::Empty)
        ));
    }

    #[tokio::test]
    async fn explicit_dir_excluded_duplicates_once_zero_byte_included() {
        let d = TestDir::new();
        d.write("a.txt", b"hola");
        d.write("vacio.txt", b"");
        std::fs::create_dir_all(d.path().join("sub")).unwrap();
        let store = Store::new(d.path().to_path_buf()).unwrap();
        // un directorio explícito no rompe ni entra; el duplicado cuenta una vez
        let prep = prepare(&store, Selection::Explicit(vec!["sub".into(), "a.txt".into(), "a.txt".into(), "vacio.txt".into()]))
            .await
            .unwrap();
        assert!(prep.zip_name.starts_with("cueva-2-archivos-"), "{}", prep.zip_name);
        assert!(prep.zip_name.ends_with(".zip"));
        assert_zip(&std::fs::read(&prep.path).unwrap());
        // solo un directorio: lote vacío
        assert!(matches!(
            prepare(&store, Selection::Explicit(vec!["sub".into()])).await,
            Err(PrepError::Empty)
        ));
    }

    #[test]
    fn totals_limit_over_sizes() {
        assert_eq!(check_totals([1, 2, 3]).unwrap(), 6);
        assert_eq!(check_totals([MAX_TOTAL_BYTES]).unwrap(), MAX_TOTAL_BYTES);
        assert!(matches!(check_totals([MAX_TOTAL_BYTES, 1]), Err(PrepError::TooLarge)));
        assert!(matches!(check_totals([u64::MAX, 1]), Err(PrepError::TooLarge)));
    }

    #[tokio::test]
    async fn too_many_and_invalid_names() {
        let d = TestDir::new();
        let store = Store::new(d.path().to_path_buf()).unwrap();
        let names: Vec<String> = (0..=MAX_NAMES).map(|i| format!("f{i}.txt")).collect();
        assert!(matches!(prepare(&store, Selection::Explicit(names)).await, Err(PrepError::TooMany)));
        assert!(matches!(
            prepare(&store, Selection::Explicit(vec!["../evil.txt".into()])).await,
            Err(PrepError::Invalid(_))
        ));
    }
}
