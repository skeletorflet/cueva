mod config;
mod img;
mod store;
mod zipprep;
mod zipstore;

use axum::{
    body::Body,
    extract::{DefaultBodyLimit, Multipart, Path as UrlPath, Query, Request, State},
    http::{header, HeaderMap, HeaderValue, StatusCode},
    response::{Html, IntoResponse, Response},
    routing::{delete, get, post},
    Json, Router,
};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, SystemTime},
};
use tokio::{fs, io::{AsyncWriteExt, BufWriter}};
use tower::ServiceExt;
use tower_http::services::ServeFile;

struct App {
    store: Arc<store::Store>,
    key: String,
    qr: String,
    url: String,
    config: config::Config,
}
type S = State<Arc<App>>;
type Res<T> = Result<T, (StatusCode, String)>;

/// Borra lo que supere el TTL y las miniaturas huérfanas. Corre cada JANITOR_SECS.
async fn janitor(store: Arc<store::Store>, cfg: config::Config) {
    let ttl = cfg.ttl_secs;
    let mut tick = tokio::time::interval(Duration::from_secs(cfg.janitor_secs));
    loop {
        tick.tick().await;
        let (files, thumbs) = store.sweep(ttl, SystemTime::now());
        if files > 0 || thumbs > 0 {
            println!("janitor: {files} archivo(s) y {thumbs} miniatura(s) borrados (TTL {} h)", ttl / 3600);
        }
    }
}

/// Único adaptador de errores de dominio a HTTP, compartido por todos los handlers.
trait HttpError {
    fn into_http(self) -> (StatusCode, String);
}

impl HttpError for store::StoreError {
    fn into_http(self) -> (StatusCode, String) {
        match self {
            store::StoreError::Invalid(m) => (StatusCode::BAD_REQUEST, m),
            store::StoreError::NotFound(m) => (StatusCode::NOT_FOUND, m),
            store::StoreError::Io(e) => fail(e),
        }
    }
}

impl HttpError for zipprep::PrepError {
    fn into_http(self) -> (StatusCode, String) {
        match self {
            zipprep::PrepError::TooMany => (StatusCode::BAD_REQUEST, "demasiados archivos en el lote".to_string()),
            zipprep::PrepError::Empty => (StatusCode::NOT_FOUND, "no hay archivos para descargar".to_string()),
            zipprep::PrepError::TooLarge => (StatusCode::BAD_REQUEST, "el lote supera 4 GB, elegí menos archivos".to_string()),
            zipprep::PrepError::Invalid(m) => (StatusCode::BAD_REQUEST, m),
            zipprep::PrepError::Io(e) => fail(e),
        }
    }
}

fn http_err(e: impl HttpError) -> (StatusCode, String) {
    e.into_http()
}

fn fail(e: impl std::fmt::Display) -> (StatusCode, String) {
    (StatusCode::INTERNAL_SERVER_ERROR, e.to_string())
}

/// borra temporal aunque el celular corte a mitad
struct Tmp(PathBuf);
impl Drop for Tmp {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

async fn upload(State(app): S, mut form: Multipart) -> Res<Response> {
    let mut uploaded = None;
    while let Some(mut field) = form.next_field().await.map_err(fail)? {
        let Some(name) = field.file_name().map(store::clean) else { continue };
        let tmp = Tmp(app.store.upload_tmp_path());
        let mut file = BufWriter::with_capacity(256 * 1024, fs::File::create(&tmp.0).await.map_err(fail)?);
        while let Some(chunk) = field.chunk().await.map_err(fail)? {
            file.write_all(&chunk).await.map_err(fail)?;
        }
        file.flush().await.map_err(fail)?;
        drop(file);

        // imagen rota o rara: img devuelve Undecodable/KeepOriginal y se guarda el original
        let outcome = if store::has_thumb(&name) {
            img::compress_with(&tmp.0).await.map_err(fail)?
        } else {
            img::CompressOutcome::KeepOriginal
        };
        let entry = app.store.publish(&tmp.0, &name, outcome).await.map_err(http_err)?;
        // miniatura lista antes de que el cliente pida la grilla (spawn queda en el handler)
        if entry.thumb {
            let a = Arc::clone(&app);
            let n = entry.name.clone();
            let p = entry.path.clone();
            tokio::spawn(async move {
                if let Err((_, e)) = render_thumb(&a, &n, &p).await {
                    eprintln!("miniatura {n}: {e}");
                }
            });
        }
        uploaded = Some(entry);
    }
    if let Some(item) = uploaded {
        let mut res = Json(item).into_response();
        *res.status_mut() = StatusCode::CREATED;
        Ok(res)
    } else {
        Err((StatusCode::BAD_REQUEST, "no se recibió ningún archivo".into()))
    }
}

async fn list(State(app): S, headers: HeaderMap) -> Res<Response> {
    let mut out = app.store.list().await.map_err(fail)?;
    out.sort_by(|a, b| b.time.cmp(&a.time));
    // ETag barato sobre nombre + tamaño + fecha: el cliente sondea cada 3 s y recibe 304
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for it in &out {
        for b in it.name.as_bytes().iter().chain(&it.size.to_le_bytes()).chain(&it.time.to_le_bytes()) {
            hash ^= *b as u64;
            hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        }
    }
    let etag = format!("\"{hash:016x}\"");
    let not_modified = headers
        .get(header::IF_NONE_MATCH)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v == etag);
    let mut res = if not_modified {
        StatusCode::NOT_MODIFIED.into_response()
    } else {
        Json(out).into_response()
    };
    let h = res.headers_mut();
    if let Ok(v) = HeaderValue::from_str(&etag) {
        h.insert(header::ETAG, v);
    }
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    Ok(res)
}

/// Content-Disposition con nombre ASCII + RFC 5987 para acentos/emoji.
fn disposition(kind: &str, name: &str) -> HeaderValue {
    let ascii: String =
        name.chars().map(|c| if c.is_ascii_alphanumeric() || " .-_()[]".contains(c) { c } else { '_' }).collect();
    let mut enc = String::new();
    for b in name.as_bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => enc.push(*b as char),
            _ => enc.push_str(&format!("%{b:02X}")),
        }
    }
    let fallback = if ascii.trim().is_empty() { "archivo".to_string() } else { ascii };
    HeaderValue::from_str(&format!("{kind}; filename=\"{fallback}\"; filename*=UTF-8''{enc}"))
        .unwrap_or_else(|_| HeaderValue::from_static("attachment"))
}

async fn download(State(app): S, UrlPath(name): UrlPath<String>, Query(q): Query<HashMap<String, String>>, req: Request) -> Res<Response> {
    let path = app.store.safe_path(&name).map_err(http_err)?;
    let meta = fs::metadata(&path).await.map_err(|_| (StatusCode::NOT_FOUND, "no existe".to_string()))?;
    if !meta.is_file() {
        return Err((StatusCode::NOT_FOUND, "no existe".into()));
    }
    // ServeFile soporta Range (video en iPhone)
    let mut res = ServeFile::new(path).oneshot(req).await.map_err(fail)?.into_response();
    let force = q.contains_key("dl");
    let inline = !force && store::is_inline(&name);
    let h = res.headers_mut();
    h.insert(header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    h.insert(header::CACHE_CONTROL, app.config.cache_header());
    h.insert(
        header::CONTENT_DISPOSITION,
        disposition(if inline { "inline" } else { "attachment" }, &name),
    );
    Ok(res)
}

async fn remove(State(app): S, UrlPath(name): UrlPath<String>) -> Res<StatusCode> {
    app.store.remove(&name).await.map_err(http_err)?;
    Ok(StatusCode::NO_CONTENT)
}

/// Genera la miniatura una sola vez y la guarda cacheada vía store.
/// Inde­codificable → 415 (la subida conservó el original con 200).
async fn render_thumb(app: &Arc<App>, name: &str, src: &Path) -> Res<Vec<u8>> {
    let data = img::thumbnail_with(src).await.map_err(|e| match e {
        img::ThumbError::Undecodable => (StatusCode::UNSUPPORTED_MEDIA_TYPE, "no es una imagen".to_string()),
        img::ThumbError::Io(io) => fail(io),
    })?;
    app.store.write_thumb_cache(name, &data).await;
    Ok(data)
}

async fn thumb(State(app): S, UrlPath(name): UrlPath<String>) -> Res<Response> {
    let src = app.store.safe_path(&name).map_err(http_err)?;
    if !store::has_thumb(&name) {
        return Err((StatusCode::UNSUPPORTED_MEDIA_TYPE, "no es una imagen".into()));
    }
    let meta = fs::metadata(&src).await.map_err(|_| (StatusCode::NOT_FOUND, "no existe".to_string()))?;
    if !meta.is_file() {
        return Err((StatusCode::NOT_FOUND, "no existe".into()));
    }
    let bytes = match app.store.cached_thumb(&name, meta.modified().ok()).await {
        Some(b) => b,
        None => render_thumb(&app, &name, &src).await?,
    };
    let mut res = Response::new(Body::from(bytes));
    let h = res.headers_mut();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static("image/jpeg"));
    h.insert(header::CACHE_CONTROL, app.config.cache_header());
    h.insert(header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    Ok(res)
}

/// Descarga en lote: arma el ZIP en disco y lo sirve nativo (sin cargar en RAM).
async fn zip_files(State(app): S, Query(pairs): Query<Vec<(String, String)>>) -> Res<Response> {
    // se parsea a mano porque serde_urlencoded no acepta claves repetidas (?n=a&n=b)
    let mut wanted_names: Vec<String> = Vec::new();
    let mut all = false;
    for (k, v) in pairs {
        match k.as_str() {
            "n" => wanted_names.push(v),
            "all" if v == "1" || v == "true" => all = true,
            _ => {}
        }
    }
    let selection = if all || wanted_names.is_empty() {
        zipprep::Selection::All
    } else {
        zipprep::Selection::Explicit(wanted_names)
    };
    let prep = zipprep::prepare(&app.store, selection).await.map_err(http_err)?;
    let req = Request::builder().uri("/").body(Body::empty()).map_err(fail)?;
    let mut res = ServeFile::new(prep.path.clone()).oneshot(req).await.map_err(fail)?.into_response();
    let name = &prep.zip_name;
    let h = res.headers_mut();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static("application/zip"));
    h.insert(header::CONTENT_DISPOSITION, disposition("attachment", &name));
    h.insert(header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    Ok(res)
}

const ICON: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 512 512" role="img" aria-label="Cueva">
<rect width="512" height="512" rx="72" fill="#141110"/>
<path d="M256 96c-88 0-160 72-160 160v176c0 13 11 24 24 24h88V272c0-26 22-48 48-48s48 22 48 48v184h88c13 0 24-11 24-24V256c0-88-72-160-160-160z" fill="#d98ab6"/>
<circle cx="256" cy="56" r="16" fill="#fbf8f4" opacity=".85"/>
</svg>"##;

async fn index(State(app): S) -> Response {
    let html = include_str!("index.html")
        .replace("{{B}}", &format!("/{}", app.key))
        .replace("{{CSS}}", include_str!("style.css"))
        .replace("{{JS}}", include_str!("app.js"));
    let mut res = Html(html).into_response();
    res.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    res
}

fn manifest(key: &str) -> String {
    format!(
        r##"{{
  "name": "Cueva · compartir archivos",
  "short_name": "Cueva",
  "description": "Compartí archivos al instante entre tu compu y el celular, sin cables ni nube.",
  "start_url": "/{key}",
  "scope": "/{key}",
  "display": "standalone",
  "background_color": "#fbf8f4",
  "theme_color": "#fbf8f4",
  "icons": [{{ "src": "/{key}/icon.svg", "sizes": "any", "type": "image/svg+xml", "purpose": "any maskable" }}]
}}"##
    )
}

/// Arma el router completo; `main` solo provee el estado y sirve.
fn router(app: Arc<App>) -> Router {
    let key = app.key.clone();
    let rkey = key.clone();
    let routes = Router::new()
        .route("/", get(index))
        .route("/icon.svg", get(|| async { ([(header::CONTENT_TYPE, "image/svg+xml")], ICON) }))
        .route(
            "/manifest.webmanifest",
            get(move || async move { ([(header::CONTENT_TYPE, "application/manifest+json")], manifest(&rkey)) }),
        )
        .route("/qr", get(|State(a): S| async move { ([(header::CONTENT_TYPE, "image/svg+xml")], a.qr.clone()) }))
        .route("/url", get(|State(a): S| async move { a.url.clone() }))
        .route("/api/files", get(list))
        .route("/api/zip", get(zip_files))
        .route("/api/upload", post(upload).layer(DefaultBodyLimit::disable()))
        .route("/api/files/{name}", delete(remove))
        .route("/t/{name}", get(thumb))
        .route("/f/{name}", get(download));
    Router::new()
        .nest(&format!("/{key}"), routes)
        // la misma página con barra final (favoritos, "agregar a inicio")
        .route(&format!("/{key}/"), get(index))
        .with_state(app)
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    use qrcode::{
        render::{svg, unicode::Dense1x2},
        QrCode,
    };

    let dir = PathBuf::from("compartidos");
    let store = Arc::new(store::Store::new(dir)?);
    store.cleanup_startup();
    let cfg = config::Config::from_env();
    let port = cfg.port;
    let key = store.key().to_string();
    let base = cfg.public_url.clone().unwrap_or_else(|| format!("http://{}:{}", cfg.lan_ip, cfg.port));
    let url = format!("{base}/{key}");
    let code = QrCode::new(&url)?;
    let listener = tokio::net::TcpListener::bind(("0.0.0.0", port)).await?;

    println!("{}", code.render::<Dense1x2>().dark_color(Dense1x2::Light).light_color(Dense1x2::Dark).build());
    println!("Cueva lista: {url}");
    println!("TTL: {} h · caché: {} s", cfg.ttl_secs / 3600, cfg.cache_secs);
    tokio::spawn(janitor(store.clone(), cfg.clone()));

    let app = Arc::new(App {
        qr: code.render::<svg::Color>().min_dimensions(260, 260).build(),
        url: url.clone(),
        store,
        key: key.clone(),
        config: cfg.clone(),
    });
    let router = router(app);

    if !cfg.no_open && !cfg.is_public() {
        let _ = open::that(&url);
    }
    axum::serve(listener, router).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering as AOrd};

    static N: AtomicUsize = AtomicUsize::new(0);
    const TEST_KEY: &str = "0123456789abcdef";

    struct TestDir(PathBuf);
    impl TestDir {
        fn new() -> Self {
            let p = std::env::temp_dir().join(format!("cueva-main-{}-{}", std::process::id(), N.fetch_add(1, AOrd::Relaxed)));
            std::fs::create_dir_all(&p).unwrap();
            std::fs::write(p.join(".key"), TEST_KEY).unwrap();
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

    fn test_router(dir: &Path) -> Router {
        let store = Arc::new(store::Store::new(dir.to_path_buf()).unwrap());
        assert_eq!(store.key(), TEST_KEY);
        let cfg = config::Config::parse(|k| (k == "IP").then(|| "127.0.0.1".into()));
        router(Arc::new(App {
            store,
            key: TEST_KEY.into(),
            qr: String::new(),
            url: format!("http://127.0.0.1/{TEST_KEY}"),
            config: cfg,
        }))
    }

    async fn body_text(res: axum::response::Response) -> String {
        let bytes = axum::body::to_bytes(res.into_body(), usize::MAX).await.unwrap();
        String::from_utf8_lossy(&bytes).into_owned()
    }

    fn req(method: &str, uri: String) -> axum::http::Request<Body> {
        axum::http::Request::builder().method(method).uri(uri).body(Body::empty()).unwrap()
    }

    #[tokio::test]
    async fn list_empty_etag_and_304() {
        let d = TestDir::new();
        let r = test_router(d.path());
        let res = r.clone().oneshot(req("GET", format!("/{TEST_KEY}/api/files"))).await.unwrap();
        assert_eq!(res.status(), StatusCode::OK);
        let etag = res.headers().get(header::ETAG).unwrap().clone();
        assert_eq!(body_text(res).await, "[]");
        let res2 = r
            .oneshot(
                axum::http::Request::builder()
                    .uri(format!("/{TEST_KEY}/api/files"))
                    .header(header::IF_NONE_MATCH, etag)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(res2.status(), StatusCode::NOT_MODIFIED);
    }

    #[tokio::test]
    async fn upload_download_delete_flow() {
        let d = TestDir::new();
        let r = test_router(d.path());
        let boundary = "----cueva-test-boundary";
        let body = format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"nota.txt\"\r\nContent-Type: text/plain\r\n\r\nhola cueva\r\n--{boundary}--\r\n"
        );
        let res = r
            .clone()
            .oneshot(
                axum::http::Request::builder()
                    .method("POST")
                    .uri(format!("/{TEST_KEY}/api/upload"))
                    .header(header::CONTENT_TYPE, format!("multipart/form-data; boundary={boundary}"))
                    .body(Body::from(body))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::CREATED);
        let text = body_text(res).await;
        assert!(text.contains("\"name\":\"nota.txt\""), "{text}");
        assert!(text.contains("\"kind\":\"doc\""), "{text}");
        assert!(text.contains("\"thumb\":false"), "{text}");
        assert_eq!(std::fs::read(d.path().join("nota.txt")).unwrap(), b"hola cueva");

        let res = r.clone().oneshot(req("GET", format!("/{TEST_KEY}/f/nota.txt"))).await.unwrap();
        assert_eq!(res.status(), StatusCode::OK);
        assert_eq!(body_text(res).await, "hola cueva");

        let res = r.clone().oneshot(req("DELETE", format!("/{TEST_KEY}/api/files/nota.txt"))).await.unwrap();
        assert_eq!(res.status(), StatusCode::NO_CONTENT);
        assert!(!d.path().join("nota.txt").exists());

        let res = r.oneshot(req("GET", format!("/{TEST_KEY}/api/files"))).await.unwrap();
        assert_eq!(res.status(), StatusCode::OK);
        assert_eq!(body_text(res).await, "[]");
    }

    #[tokio::test]
    async fn corrupt_image_uploads_but_thumb_is_415() {
        let d = TestDir::new();
        let r = test_router(d.path());
        let boundary = "----cueva-test-boundary";
        let body = format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"roto.jpg\"\r\nContent-Type: image/jpeg\r\n\r\nesto no es una imagen\r\n--{boundary}--\r\n"
        );
        let res = r
            .clone()
            .oneshot(
                axum::http::Request::builder()
                    .method("POST")
                    .uri(format!("/{TEST_KEY}/api/upload"))
                    .header(header::CONTENT_TYPE, format!("multipart/form-data; boundary={boundary}"))
                    .body(Body::from(body))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::CREATED);
        assert!(d.path().join("roto.jpg").exists());
        let res = r.oneshot(req("GET", format!("/{TEST_KEY}/t/roto.jpg"))).await.unwrap();
        assert_eq!(res.status(), StatusCode::UNSUPPORTED_MEDIA_TYPE);
    }

    #[tokio::test]
    async fn thumb_gate_rejects_text() {
        let d = TestDir::new();
        let r = test_router(d.path());
        let res = r.oneshot(req("GET", format!("/{TEST_KEY}/t/nota.txt"))).await.unwrap();
        assert_eq!(res.status(), StatusCode::UNSUPPORTED_MEDIA_TYPE);
    }

    #[test]
    fn entry_carries_kind_and_thumb() {
        let mk = |n: &str| store::FileEntry::new(n.into(), PathBuf::from(n), 10, 20);
        let gif = mk("foto.gif");
        assert_eq!((gif.kind, gif.thumb), ("image", false));
        let tif = mk("foto.tif");
        assert_eq!((tif.kind, tif.thumb), ("image", true));
        assert_eq!(mk("clip.mp4").kind, "video");
        assert_eq!(mk("x.xyz").kind, "file");
        let e = mk("canción.mp3");
        assert_eq!((e.kind, e.thumb, e.size, e.time), ("audio", false, 10, 20));
    }
}
