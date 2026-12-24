use std::{path::PathBuf, sync::Arc};

use typst::{
    Library, World,
    diag::FileError,
    foundations::{Bytes, Datetime, Dict, Duration, Value},
    syntax::{
        FileId, RootedPath, Source, VirtualPath, VirtualRoot,
        package::PackageSpec,
    },
    text::{Font, FontBook},
    utils::LazyHash,
};

/// A `World` that tries not to depend on not-explicitly-configured host details.
///
/// Uses the `ZplHost` for all static details and then adds the template file / inputs to it.
pub struct ZplWorld {
    host: Arc<ZplHost>,
    main: FileId,
    main_source: Source,
    /// Override if we should not use the global root to resolve file imports.
    project: Option<PathBuf>,
    library: LazyHash<Library>,
}

pub struct ZplHost {
    fonts: Vec<Font>,
    font_book: LazyHash<FontBook>,
    root: Option<PathBuf>,
    pkg_search_roots: Vec<PathBuf>,
}

#[derive(serde::Serialize, Clone)]
pub struct PrinterLabel {
    /// Width of the label in mm.
    pub width: f32,
    /// Height of the label in mm.
    pub height: f32,
    /// Space to reserve on the left of the label, as by printed direction.
    pub margin_left: f32,
    /// Space to reserve on the right of the label, as by printed direction.
    pub margin_right: f32,
    /// Space to reserve on top of the label, as by printed direction.
    pub margin_top: f32,
    /// Space to reserve at the bottom of the label, as by printed direction.
    pub margin_bottom: f32,
}

impl World for ZplWorld {
    fn library(&self) -> &LazyHash<Library> {
        &self.library
    }

    fn book(&self) -> &LazyHash<FontBook> {
        &self.host.font_book
    }

    fn main(&self) -> FileId {
        self.main
    }

    fn source(&self, id: FileId) -> Result<Source, FileError> {
        log::trace!("Loading source: {id:?}");
        if id == self.main {
            log::trace!("Resolved to main");
            return Ok(self.main_source.clone());
        }

        let abspath = self.resolve_non_main_to_path(id)?;
        let data = std::fs::read_to_string(&abspath)
            .map_err(|io| FileError::from_io(io, &abspath))?;

        return Ok(Source::new(id, data));
    }

    fn file(&self, id: FileId) -> Result<Bytes, FileError> {
        // FIXME: this is really the same thing as `source`, factor out the path searching portion?
        log::trace!("Loading file: {id:?}");
        if id == self.main {
            log::trace!("Resolved to main");
            return Ok(Bytes::from_string(self.main_source.text().to_owned()));
        }

        let abspath = self.resolve_non_main_to_path(id)?;
        let data = std::fs::read(&abspath)
            .map_err(|io| FileError::from_io(io, &abspath))?;

        return Ok(Bytes::new(data));
    }

    fn font(&self, index: usize) -> Option<Font> {
        self.host.fonts.get(index).cloned()
    }

    fn today(&self, offset: Option<Duration>) -> Option<Datetime> {
        if offset.is_some() {
            return None;
        }

        let now = time::UtcDateTime::now();
        let now = time::PrimitiveDateTime::new(now.date(), now.time());
        Some(Datetime::Datetime(now))
    }
}

impl ZplHost {
    pub fn builder() -> ZplHost {
        let mut fonts = vec![];

        if let Ok(tf) =
            std::fs::read("/usr/share/fonts/gsfonts/NimbusSans-Regular.otf")
        {
            let font_bytes = Bytes::new(tf);
            fonts.extend(Font::iter(font_bytes));
        }

        ZplHost {
            font_book: LazyHash::new(FontBook::from_fonts(fonts.iter())),
            fonts,
            root: None,
            pkg_search_roots: vec![],
        }
    }

    pub fn with_root(self, root: PathBuf) -> ZplHost {
        ZplHost {
            root: Some(root),
            ..self
        }
    }

    pub fn with_fonts(self, root: PathBuf) -> ZplHost {
        let mut fonts = vec![];

        if let Ok(dir) = std::fs::read_dir(&root) {
            for entry in dir {
                let Ok(entry) = entry else {
                    continue;
                };

                let Ok(tf) = std::fs::read(entry.path()) else {
                    continue;
                };

                let font_bytes = Bytes::new(tf);
                fonts.extend(Font::iter(font_bytes));
            }
        }

        log::info!("Loaded {} fonts from {}", fonts.len(), root.display());

        ZplHost {
            font_book: LazyHash::new(FontBook::from_fonts(fonts.iter())),
            fonts,
            ..self
        }
    }

    /// Paths that host the package hierarchy, as `https://github.com/typst/packages/tree/packages`.
    ///
    /// That is, for `Package(@preview/fontawesome:0.5.0)` we expect to find the package at
    /// `<root>/@preview/fontawesome/0.5.0` if that search path has one.
    pub fn with_package_library_paths<P>(
        self,
        root: impl IntoIterator<Item = P>,
    ) -> ZplHost
    where
        P: AsRef<std::path::Path>,
    {
        let pkg_search_roots =
            root.into_iter().map(|p| p.as_ref().to_owned()).collect();

        ZplHost {
            pkg_search_roots,
            ..self
        }
    }

    pub fn build(self) -> Arc<Self> {
        if self.font_book.families().count() == 0 {
            log::warn!(
                "Could not load NimbusSans-Regular.otf from system fonts, nor any replacements. We're running without text rendering"
            );
        }

        Arc::new(self)
    }

    pub fn new() -> Arc<Self> {
        Self::builder().build()
    }

    /// Every template is a module. It's rendered when compiled as a document, but
    /// also we expect it to have a `main` function that can be called with the input
    /// parameters. This way, we don't need you to implement our own input mechanism which could get
    /// annoying really quick as the command line argument handling for it is awkward. Bad enough
    /// that we provide the label metadata in this way.
    pub fn template(
        self: Arc<Self>,
        template: PathBuf,
        input: &serde_json::Value,
        printer: PrinterLabel,
    ) -> ZplWorld {
        let name = template.file_name().unwrap().to_string_lossy();
        let dir = template.parent().unwrap().to_owned();

        let driver = format!(
            r#"
        #{{
          import "{name}" as main
          const label = sys.inputs.at("label")
          const arguments = json(bytes(sys.inputs.at("template-arguments")))
          main.render(arguments)
        }}"#
        );

        let library = LazyHash::new({
            let label = serde_json::to_string(&printer).unwrap();

            let dict = Dict::from_iter([
                ("label".into(), Value::Str(label.into())),
                (
                    "template-arguments".into(),
                    Value::Str(serde_json::to_string(input).unwrap().into()),
                ),
            ]);

            let mut builder = <Library as typst::LibraryExt>::builder();
            builder = builder.with_inputs(dict);
            builder.build()
        });

        let rel = VirtualPath::new("/main").unwrap();
        let rooted = RootedPath::new(VirtualRoot::Project, rel);

        let main = FileId::unique(rooted);
        let main_source = Source::new(main, driver.to_string());

        ZplWorld {
            host: self,
            library,
            main,
            main_source,
            project: Some(dir),
        }
    }

    pub fn instantiate(
        self: Arc<Self>,
        template: String,
        printer: PrinterLabel,
    ) -> ZplWorld {
        let library = LazyHash::new({
            let label = serde_json::to_string(&printer).unwrap();

            let dict =
                Dict::from_iter([("label".into(), Value::Str(label.into()))]);

            let mut builder = <Library as typst::LibraryExt>::builder();
            builder = builder.with_inputs(dict);
            builder.build()
        });

        let rel = VirtualPath::new("/main").unwrap();
        let rooted = RootedPath::new(VirtualRoot::Project, rel);

        let main = FileId::unique(rooted);
        let main_source = Source::new(main, template);

        ZplWorld {
            host: self,
            library,
            main,
            main_source,
            project: None,
        }
    }
}

impl ZplWorld {
    pub fn render_to_svg_pages(
        &self,
    ) -> Result<Vec<String>, Box<dyn std::error::Error>> {
        struct CompilationFailed;

        impl core::fmt::Display for CompilationFailed {
            fn fmt(
                &self,
                f: &mut core::fmt::Formatter<'_>,
            ) -> core::fmt::Result {
                write!(f, "Compilation failed, consult console")
            }
        }

        impl core::fmt::Debug for CompilationFailed {
            fn fmt(
                &self,
                f: &mut core::fmt::Formatter<'_>,
            ) -> core::fmt::Result {
                write!(f, "{}", self)
            }
        }

        impl core::error::Error for CompilationFailed {}

        let doc = match typst::compile::<typst_layout::PagedDocument>(self) {
            typst::diag::Warned {
                output: Ok(doc), ..
            } => doc,
            typst::diag::Warned {
                output: Err(err),
                warnings,
            } => {
                eprintln!("Warnings: {warnings:#?}");
                eprintln!("Error: {err:#?}");
                return Err(Box::new(CompilationFailed));
            }
        };

        let mut svgs = vec![];

        let svg_options = typst_svg::SvgOptions {
            render_bleed: false,
            pretty: false,
            ..Default::default()
        };

        for (_i, page) in doc.pages().iter().enumerate() {
            svgs.push(typst_svg::svg(page, &svg_options));
        }

        Ok(svgs)
    }

    fn resolve_non_main_to_path(
        &self,
        id: FileId,
    ) -> Result<PathBuf, FileError> {
        let project_dir = self.project.as_ref().or(self.host.root.as_ref());

        let Some(root) = project_dir else {
            log::trace!("No configured root directory, no further access");
            return Err(FileError::AccessDenied);
        };

        log::trace!("Source root {:?}", id.root());
        match id.root() {
            VirtualRoot::Project => {
                let vpath = id.vpath().get_without_slash();
                let abspath = root.join(vpath);
                log::trace!("Okay: {}", abspath.display());
                Ok(abspath)
            }
            VirtualRoot::Package(pkg) => {
                let pkg = self.select_package_dir(&pkg)?;
                let vpath = id.vpath().get_without_slash();
                let abspath = pkg.join(vpath);
                log::trace!("Okay: {}", abspath.display());
                Ok(abspath)
            }
        }
    }

    fn select_package_dir(
        &self,
        pkg: &PackageSpec,
    ) -> Result<PathBuf, FileError> {
        for root in &self.host.pkg_search_roots {
            let candidate = root
                .join(pkg.namespace.as_str())
                .join(pkg.name.as_str())
                .join(pkg.version.to_string());

            log::trace!("Candidate at {}", candidate.display());

            if candidate.is_dir() {
                log::trace!("Found package {} at {}", pkg, candidate.display());
                return Ok(candidate);
            }
        }

        log::trace!("Package {} not found in search roots", pkg);
        Err(FileError::AccessDenied)
    }
}
