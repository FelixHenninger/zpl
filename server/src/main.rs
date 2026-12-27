mod app;
mod configuration;
mod data_uri;
mod ipp;
mod job;
mod physical_printer;
mod spa;

use crate::app::App;

use axum::{
    extract::{Path, State},
    routing::{get, post},
    Json, Router,
};
use clap::Parser;

use std::{collections::HashMap, path::PathBuf, sync::Arc};
use tokio::{sync::RwLock, task::JoinSet};

pub struct ShutdownToken;

#[derive(Clone)]
pub struct Server {
    inner: Arc<RwLock<PrintResources>>,
}

struct PrintResources {
    cfg_path: PathBuf,
    configuration: Option<Arc<configuration::Configuration>>,
    active_printer: JoinSet<()>,
    printer: HashMap<String, PrintQueue>,
    typst: Arc<zpl_typst::ZplHost>,
}

struct PrintQueue {
    printer: physical_printer::PhysicalPrinter,
    driver: physical_printer::Driver,
}

async fn reload(State(state): State<Server>) -> String {
    let configuration = match {
        let state = state.inner.read().await;
        configuration::Configuration::from_file(&state.cfg_path).await
    } {
        Ok(cfg) => cfg,
        Err(error) => {
            return error.to_string();
        }
    };

    let mut state = state.inner.write().await;

    // Drop all standing connections.
    state.printer.clear();

    // And wait for them to finalize, just because. Dropping should be fine but isn't as nice. They
    // should be dropped by themselves? Maybe we should just shove them into the background.
    while let Some(_next) = state.active_printer.join_next().await {}

    {
        let mut host = zpl_typst::ZplHost::builder();

        if let Some(typst) = &configuration.typst {
            let root = configuration.resolve_path(&typst.root);

            // Ensure that is an absolute path.
            let root = match root.canonicalize() {
                Ok(path) => path,
                Err(err) => {
                    return err.to_string();
                }
            };

            host = host.with_root(root);

            if let Some(fonts) = &typst.fonts {
                let fonts = configuration.resolve_path(fonts);
                host = host.with_fonts(fonts.into_owned());
            }

            let packages = typst
                .packages
                .iter()
                .map(|path| configuration.resolve_path(path));

            host = host.with_package_library_paths(packages);
        }

        state.typst = host.build();
    }

    for (name, printer) in &configuration.printers {
        let Some(printer) = physical_printer::LabelPrinter::new(
            &configuration,
            printer.clone(),
        ) else {
            log::warn!(
                "Skipping printer {} due to invalid configuration",
                name
            );
            continue;
        };

        let (driver, con) = physical_printer::Driver::new(&printer);
        let mut printer = physical_printer::PhysicalPrinter::new(printer);
        printer.attach_typst(state.typst.clone());

        let con = con.with_name(name.clone());
        state.active_printer.spawn(printer.clone().drive(con));

        let queue = PrintQueue { printer, driver };
        state.printer.insert(name.clone(), queue);
    }

    state.configuration = Some(Arc::new(configuration));

    "Success".to_string()
}

async fn push_job(
    State(state): State<Server>,
    Path(printer): Path<String>,
    Json(payload): Json<job::PrintApi>,
) -> String {
    let inner = state.inner.read().await;
    log::debug!("New job asked");

    let Some(configuration) = inner.configuration.as_deref() else {
        log::error!("Job API hit with no configuration loaded");
        return "No configuration loaded".to_string();
    };

    let Some(queue) = inner.printer.get(&printer) else {
        return "No such printer".to_string();
    };

    log::debug!("Job to be verified");
    let job = match queue.printer.verify_label(&payload, configuration).await {
        Ok(job) => job,
        Err(err) => return err,
    };

    let interest = queue.printer.interest();
    let task = physical_printer::Task::Job {
        print_job: job,
        keep_up: interest,
    };

    log::info!("Job to be sent to the printer");
    match queue.driver.send_job(task).await {
        Ok(()) => "ok".to_string(),
        Err(err) => err.to_string(),
    }
}

async fn preview_job(
    State(state): State<Server>,
    Path(printer): Path<String>,
    Json(payload): Json<job::PrintApi>,
) -> Result<Json<job::Preview>, String> {
    let inner = state.inner.read().await;
    log::debug!("New job asked");

    let Some(cfg) = inner.configuration.as_deref() else {
        log::error!("Preview API hit with no configuration loaded");
        return Err("No configuration loaded".to_string());
    };

    let Some(queue) = inner.printer.get(&printer) else {
        return Err("No such printer".to_string());
    };

    let job = match payload.validate_as_job(cfg) {
        Ok(job) => job,
        Err(error) => return Err(error.to_string()),
    };

    let Some(host) = queue.printer.host() else {
        return Err("Printer not yet reached, no preview".to_string());
    };

    let status = queue.printer.status();
    let label = job.into_label(&status.printer_label.0.label.dimensions, &host);

    let mut options = queue.printer.status().printer_label.0.print_options();
    options.render.typst = Some(inner.typst.clone());

    let mut pages: Vec<data_uri::DataUri> = vec![];

    label
        .render_with_page_callback(&options.render, |img| {
            let mut img_data = std::io::Cursor::new(vec![]);
            img.write_to(&mut img_data, image::ImageFormat::Png)
                .unwrap();
            pages.push(data_uri::DataUri {
                mime: "image/png".to_string(),
                data: Arc::from(img_data.into_inner()),
            })
        })
        .await
        .map_err(|err| err.to_string())?;

    Ok(Json(job::Preview { pages }))
}

async fn status(State(state): State<Server>) -> String {
    let inner = state.inner.read().await;

    let map: HashMap<String, serde_json::Value> = inner
        .printer
        .iter()
        .map(|(name, queue)| {
            let description = serde_json::to_value(queue.printer.status())
                .unwrap_or_default();
            (name.clone(), description)
        })
        .collect();

    serde_json::to_string(&map).unwrap()
}

fn main() {
    // Tokio would steal our initialization, apart from the filter. The environment variable parsing
    // would not be able to change any setting though.
    env_logger::Builder::default()
        .filter(None, log::LevelFilter::Trace)
        .parse_env(std::env::var("RUST_LOG").unwrap_or_default())
        .init();

    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("tokio runtime failed to initialize");

    rt.block_on(inner_main());
}

async fn inner_main() {
    let config = App::parse();

    let state = Server::new(config.configuration.into());
    // This ensures that reload is the canonical way of loading configuration etc, which is
    // asynchronous and ensures you can change anything while running.
    let initial_load = reload(State(state.clone())).await;

    let listener = tokio::net::TcpListener::bind(config.listen).await.unwrap();
    let ipp = ipp::server_options(&state, &listener).await;

    assert_eq!(initial_load, "Success");

    let has_ipp = state
        .inner
        .read()
        .await
        .configuration
        .as_ref()
        .is_some_and(|cfg| cfg.ipp.as_ref().is_some_and(|ipp| ipp.enabled));

    let _advertiser = if has_ipp {
        Some(
            ipp::mdns::Advertiser::register_all(&ipp.printers, ipp.port)
                .unwrap(),
        )
    } else {
        None
    };

    let mut app = Router::new()
        .route("/", get(spa::frontpage))
        .route("/index.html", get(spa::frontpage))
        .route("/static/style.css", get(spa::static_style_css))
        .route("/static/index.js", get(spa::frontpage_js))
        .route("/api/v1/info", get(status))
        .route("/api/v1/reload", post(reload))
        .route("/api/v1/print/{printer}", post(push_job))
        .route("/api/v1/preview/{printer}", post(preview_job))
        .with_state(state);

    if has_ipp {
        // Cursed: it'd be nice to use `merge` but `ipp-printer-app` will *always* register an route
        // for `/` and for `/icon.png` and that overlaps with our own SPA. There's no good way of
        // using its handler itself which is private.
        app = app.fallback_service(
            // Printed PDF may be quite large (with images).
            ipp::Server::router(ipp)
                .layer(axum::extract::DefaultBodyLimit::max(2 << 27)),
        );
    }

    axum::serve(listener, app).await.unwrap()
}

impl Server {
    pub fn new(configuration: PathBuf) -> Self {
        Server {
            inner: Arc::new(RwLock::new(PrintResources {
                cfg_path: configuration,
                configuration: None,
                active_printer: Default::default(),
                printer: Default::default(),
                typst: zpl_typst::ZplHost::new(),
            })),
        }
    }
}
