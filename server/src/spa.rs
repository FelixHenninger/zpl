use axum::{http::header::CONTENT_TYPE, response::IntoResponse};
use std::{borrow::Cow, path::PathBuf};

fn dev_build_projdir() -> Option<PathBuf> {
    // We use this macro because it is sensitive to `rustc`'s `--remap-path-scope`. This avoids us
    // embedding the build path into the binary when we did not intend it.
    #[track_caller]
    fn extract_caller() -> &'static str {
        std::panic::Location::caller().file()
    }

    let file = extract_caller();
    log::info!("{}", std::path::Path::new(file).display());

    std::env::args_os()
        .next()
        .and_then(|cwd| {
            std::path::Path::new(&cwd)
                .ancestors()
                .find(|ancestor| ancestor.join("Cargo.toml").exists())
                .map(|ancestor| ancestor.to_path_buf())
        })
        .filter(|projdir| projdir.join("target/CACHEDIR.TAG").exists())
}

struct HotResource {
    content: &'static str,
    from_path: &'static str,
    mime: &'static str,
}

macro_rules! HotResource {
    (path: $path:literal, mime: $mime:literal $(,)*) => {
        HotResource {
            content: include_str!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/web/",
                $path
            )),
            from_path: concat!(file!(), "/../../web/", $path),
            mime: $mime,
        }
    };
}

pub async fn frontpage() -> impl IntoResponse {
    HotResource! {
        path: "index.html",
        mime: "text/html",
    }
    .or_load()
    .await
}

pub async fn frontpage_js() -> impl IntoResponse {
    HotResource! {
        path: "static/index.js",
        mime: "application/javascript",
    }
    .or_load()
    .await
}

pub async fn static_style_css() -> impl IntoResponse {
    HotResource! {
        path: "static/style.css",
        mime: "text/css",
    }
    .or_load()
    .await
}

impl HotResource {
    async fn or_load(self) -> impl IntoResponse {
        let headers = [(CONTENT_TYPE, self.mime)];

        let Some(projdir) = dev_build_projdir() else {
            log::info!("Serving {} from embedded resource", self.from_path);
            return (headers, Cow::Borrowed(self.content));
        };

        // We assume that there are project sources on disk from here on.
        let path = std::path::Path::new(&self.from_path);
        let mut normalized = std::path::PathBuf::new();
        for component in path.components() {
            match component {
                std::path::Component::Normal(part)
                    if part.eq_ignore_ascii_case("..") =>
                {
                    normalized.pop();
                }
                std::path::Component::ParentDir => {
                    normalized.pop();
                }
                std::path::Component::Normal(part) => normalized.push(part),
                other => normalized.push(other.as_os_str()),
            }
        }

        normalized = projdir.join(normalized);
        eprintln!("Loading {} from {}", self.from_path, normalized.display());

        let content = std::fs::read_to_string(normalized).unwrap();
        return (headers, Cow::Owned(content));
    }
}
