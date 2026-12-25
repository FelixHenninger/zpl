use crate::command::{
    self, BackfeedSequence, CommandSequence, MediaTracking, MediaType,
    PostPrintAction, ZplCommand,
};

#[derive(Clone, Debug)]
pub enum LabelContent {
    Image {
        img: ::image::DynamicImage,
        x: Unit,
        y: Unit,
        w: Unit,
        h: Unit,
    },
    Svg {
        code: String,
        x: Unit,
        y: Unit,
        w: Unit,
        h: Unit,
    },
    SvgTree {
        tree: resvg::usvg::Tree,
        x: Unit,
        y: Unit,
        w: Unit,
        h: Unit,
    },
    QrCode {
        content: String,
        x: Unit,
        y: Unit,
        zoom: u32,
    },
    Typst {
        code: String,
    },
    TypstJsonTemplate {
        template: std::path::PathBuf,
        data: serde_json::Value,
    },
}

#[derive(Clone, Debug)]
pub enum Unit {
    Dots(u32),
    Millimetres(f32),
}

#[derive(Clone)]
pub struct Label {
    pub content: Vec<LabelContent>,
    pub width: u32,
    pub height: u32,
    pub dpmm: u32,
}

#[derive(Default)]
pub struct PrintOptions {
    pub copies: u32,
    pub calibration: Option<PrintCalibration>,
    pub render: RenderOptions,
    /// I'm undecided about this being a good idea.
    /// Ideally we'd make the physical handling a completely separate path.
    pub postprint: PostPrintAction,
}

#[derive(Default)]
pub struct RenderOptions {
    pub typst: Option<std::sync::Arc<zpl_typst::ZplHost>>,
    pub label: Option<zpl_typst::PrinterLabel>,
    pub auto_rotate: bool,
}

pub struct PrintCalibration {
    pub home_x: Unit,
    pub label_postaction_y: Unit,
}

impl Label {
    pub fn new(width: u32, height: u32, dpmm: u32) -> Self {
        Self {
            content: vec![],
            width,
            height,
            dpmm,
        }
    }

    pub fn unit_to_dots(&self, u: &Unit) -> u32 {
        match u {
            Unit::Dots(d) => *d,
            Unit::Millimetres(mm) => (mm * self.dpmm as f32).floor() as u32,
        }
    }

    pub fn signed_unit_to_dots(&self, u: &Unit) -> i32 {
        match u {
            &Unit::Dots(d) => d.try_into().unwrap_or(i32::MAX),
            // conversion from float to integer is specified to clamp.
            Unit::Millimetres(mm) => (mm * self.dpmm as f32) as i32,
        }
    }

    pub async fn render(
        &self,
        options: &RenderOptions,
    ) -> anyhow::Result<command::CommandSequence> {
        self.render_with_page_callback(options, |_| {}).await
    }

    pub async fn render_with_page_callback(
        &self,
        options: &RenderOptions,
        mut page_callback: impl FnMut(&image::DynamicImage),
    ) -> anyhow::Result<command::CommandSequence> {
        let mut output = CommandSequence(vec![]);

        for c in &self.content {
            match c {
                LabelContent::Image { img, x, y, w, h } => {
                    let w = self.unit_to_dots(w);
                    let h = self.unit_to_dots(h);

                    let mut img = std::borrow::Cow::Borrowed(img);

                    eprintln!(
                        "Considering rotate for fit {:?}",
                        options.auto_rotate
                    );
                    if options.auto_rotate && should_rotate_image(w, h, &img) {
                        eprintln!("Rotating image for better fit");
                        let img = img.to_mut();
                        *img = img.rotate90();
                    }

                    let img = img.resize_to_fill(
                        w,
                        h,
                        ::image::imageops::FilterType::Lanczos3,
                    );

                    page_callback(&img);

                    let img_serialized =
                        crate::util::image::SerializedImage::new_z64(&img);

                    output.push(ZplCommand::MoveOrigin(
                        self.unit_to_dots(x),
                        self.unit_to_dots(y),
                    ));

                    output.push(ZplCommand::RenderImage(img_serialized));
                }
                LabelContent::Svg { code, x, y, w, h } => {
                    if options.auto_rotate {}

                    let img = crate::util::svg::render_svg(
                        code.to_string(),
                        self.unit_to_dots(w),
                        self.unit_to_dots(h),
                        options,
                    )?;

                    page_callback(&img);

                    let img_serialized =
                        crate::util::image::SerializedImage::new_z64(&img);

                    output.push(ZplCommand::MoveOrigin(
                        self.unit_to_dots(x),
                        self.unit_to_dots(y),
                    ));
                    output.push(ZplCommand::RenderImage(img_serialized));
                }
                LabelContent::SvgTree { tree, x, y, w, h } => {
                    let img = crate::util::svg::render_svg_tree(
                        tree.clone(),
                        self.unit_to_dots(w),
                        self.unit_to_dots(h),
                        options,
                    )?;

                    page_callback(&img);

                    let img_serialized =
                        crate::util::image::SerializedImage::new_z64(&img);

                    output.push(ZplCommand::MoveOrigin(
                        self.unit_to_dots(x),
                        self.unit_to_dots(y),
                    ));
                    output.push(ZplCommand::RenderImage(img_serialized));
                }
                LabelContent::Typst { code } => {
                    let Some(typst_host) = &options.typst else {
                        anyhow::bail!("Typst host not provided");
                    };

                    let Some(label) = &options.label else {
                        anyhow::bail!("Typst label setup not provided");
                    };

                    let instance = typst_host
                        .clone()
                        .instantiate(code.clone(), label.clone());

                    self.render_typst_instance(
                        options,
                        instance,
                        &mut output,
                        &mut page_callback,
                    )?;
                }
                LabelContent::TypstJsonTemplate { template, data } => {
                    let Some(typst_host) = &options.typst else {
                        anyhow::bail!("Typst host not provided");
                    };

                    let Some(label) = &options.label else {
                        anyhow::bail!("Typst label setup not provided");
                    };

                    let instance = typst_host.clone().template(
                        template.clone(),
                        data,
                        label.clone(),
                    );

                    self.render_typst_instance(
                        options,
                        instance,
                        &mut output,
                        &mut page_callback,
                    )?;
                }
                LabelContent::QrCode {
                    content,
                    x,
                    y,
                    zoom,
                } => {
                    output.push(ZplCommand::MoveOrigin(
                        self.unit_to_dots(x),
                        self.unit_to_dots(y),
                    ));
                    output.push(ZplCommand::FieldModeQRCode { zoom: *zoom });
                    output.push(ZplCommand::FieldData(format!(
                        "{}A,{}",
                        "Q", // Error correction level
                        content
                    )));
                }
            }
        }

        Ok(output)
    }

    fn render_typst_instance(
        &self,
        options: &crate::label::RenderOptions,
        instance: zpl_typst::ZplWorld,
        output: &mut command::CommandSequence,
        mut page_calback: impl FnMut(&image::DynamicImage),
    ) -> Result<(), anyhow::Error> {
        let pages = instance.render_to_svg_pages().map_err(|err| {
            anyhow::anyhow!("Typst compilation failed: {}", err)
        })?;

        let n = pages.len();

        for (i, page_svg) in pages.iter().enumerate() {
            let tree = resvg::usvg::Tree::from_str(
                &page_svg,
                &resvg::usvg::Options::default(),
            )
            .map_err(|err| {
                anyhow::anyhow!("Could not parse typst SVG: {}", err)
            })?;

            let img = crate::util::svg::render_svg_tree(
                tree,
                self.width * self.dpmm,
                self.height * self.dpmm,
                options,
            )?;

            page_calback(&img);

            let img_serialized =
                crate::util::image::SerializedImage::new_z64(&img);

            output.push(ZplCommand::RenderImage(img_serialized));

            if i != n - 1 {
                output.push(ZplCommand::EndLabel);
                output.push(ZplCommand::StartLabel);
            }
        }

        Ok(())
    }

    pub async fn print(
        &self,
        options: &PrintOptions,
    ) -> anyhow::Result<CommandSequence> {
        let mut commands = make_preamble();
        let copies = options.copies;

        let peelback = match options.postprint {
            PostPrintAction::PeelOff => {
                ZplCommand::SetBackfeedSequence(BackfeedSequence::Percent(95))
            }
            _ => ZplCommand::SetBackfeedSequence(BackfeedSequence::Default),
        };

        commands.append(CommandSequence(vec![
            ZplCommand::StartLabel,
            ZplCommand::SetPostPrintAction(options.postprint),
            peelback,
            ZplCommand::SetPrintWidth(self.width * self.dpmm),
            ZplCommand::SetLabelLength(self.height * self.dpmm),
            ZplCommand::SetHorizontalShift(0),
        ]));

        if let Some(calib) = &options.calibration {
            let home_x = self.signed_unit_to_dots(&calib.home_x);
            commands.push(ZplCommand::SetVerticalShift(home_x));
            let offset = self.signed_unit_to_dots(&calib.label_postaction_y);
            commands.push(ZplCommand::SetTearOffPosition(offset));
        }

        commands.append(self.render(&options.render).await?);

        commands.append(CommandSequence(vec![
            ZplCommand::PrintQuantity {
                total: copies,
                pause_and_cut_after: copies,
                replicates_per_serial: copies,
                cut_only: true,
            },
            ZplCommand::EndLabel,
        ]));

        Ok(commands)
    }
}

pub fn should_rotate_image(
    w: u32,
    h: u32,
    img: &::image::DynamicImage,
) -> bool {
    let aspect_label = f64::from(w) / f64::from(h);
    let aspect_image = f64::from(img.width()) / f64::from(img.height());

    (aspect_label - aspect_image).abs()
        > (aspect_label - 1.0 / aspect_image).abs()
}

pub fn make_preamble() -> CommandSequence {
    CommandSequence(vec![
        ZplCommand::SetDelimiter(','),
        ZplCommand::SetControlCommandPrefix('~'),
        ZplCommand::SetFormatCommandPrefix('^'),
        ZplCommand::StartLabel,
        ZplCommand::SetEncoding(28),
        ZplCommand::SetTearOffPosition(0),
        ZplCommand::SetVerticalShift(0),
        ZplCommand::SetMediaType(MediaType::Transfer),
        ZplCommand::SetMediaTracking(MediaTracking::NonContinuousWebSensing),
        ZplCommand::SetBackfeedSequence(BackfeedSequence::Default),
        ZplCommand::SetHome(0, 0),
        ZplCommand::SetDarkness(25),
        ZplCommand::SetHalfDensity(false),
        ZplCommand::SetSpeed { print: 4, slew: 4 },
        ZplCommand::PersistConfiguration,
        ZplCommand::SetInverted(false),
        // Adjustments
        ZplCommand::SetVerticalShift(12),
        ZplCommand::SetTearOffPosition(-20),
        ZplCommand::EndLabel,
    ])
}
