use serde::{Deserialize, Serialize};

use std::{borrow::Cow, collections::HashMap, path::Path, sync::Arc};

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Configuration {
    #[serde(skip_deserializing)]
    pub configuration_path: Option<std::path::PathBuf>,
    pub labels: HashMap<LabelIdentifier, Arc<Label>>,
    pub printers: HashMap<String, Arc<LabelPrinter>>,
    pub typst: Option<TypstConfiguration>,
    pub ipp: Option<IppConfiguration>,
}

impl Configuration {
    pub async fn from_file(path: &Path) -> anyhow::Result<Self> {
        let data = tokio::fs::read(path).await?;
        let mut cfg: Self = serde_json::de::from_slice(&data)?;
        cfg.configuration_path = Some(path.to_path_buf());
        Ok(cfg)
    }

    pub fn resolve_path<'p>(&self, path: &'p Path) -> Cow<'p, Path> {
        let Some(cfg_path) = &self.configuration_path else {
            return Cow::Borrowed(path);
        };

        let cfg_dir = cfg_path.parent().unwrap_or(cfg_path);
        Cow::Owned(cfg_dir.join(path))
    }
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct TypstConfiguration {
    /// Root directory for typst files that may be imported.
    pub root: std::path::PathBuf,
    /// Ingestion directory for font files.
    #[serde(default)]
    pub fonts: Option<std::path::PathBuf>,
    /// See [`ZplHost::with_package_library_paths`] for details.
    #[serde(default)]
    pub packages: Vec<std::path::PathBuf>,
    /// Typst files that can be called as `dazzle()` modules with json arguments.
    #[serde(default)]
    pub templates: HashMap<String, TypstJsonTemplate>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct IppConfiguration {
    pub enabled: bool,
}

#[derive(Deserialize, Serialize)]
pub struct Label {
    /// How big is this print label in the real world.
    pub dimensions: LabelDimensions,
    /// Can the label be printed on its side ("landscape mode")?
    #[serde(default)]
    pub can_rotate: bool,
    /// How is this supposed to be collected, one-by-one ?
    #[serde(default)]
    pub postprint: LabelPrintOption,
    /// After each label, put the printer into a pause before the next.
    #[serde(default)]
    pub delay_sec: Option<f32>,
}

#[derive(Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub enum LabelPrintOption {
    /// Cut after this command sequence. If the render produces more than one label, we cut only at
    /// the end?
    ///
    /// This should cut at the end of the job.
    #[default]
    Cut,
    /// There's a peeler, and we should wait until the label was taken (detected by sensor).
    ///
    /// This implies we wait on *each* label, not each job.
    PeelAndWait,
    /// Expect a manual tear off at the end of the job.
    TearPartialRibbon,
}

/// Identifies a label type.
#[derive(Deserialize, Serialize, Clone, Eq, PartialEq, Hash)]
pub struct LabelIdentifier(pub String);

/// Identifies a logical printer, i.e. one the server opens a connection to.
#[derive(Deserialize, Serialize, Clone, Eq, PartialEq, Hash)]
pub struct PrinterIdentifier(pub String);

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct LabelPrinter {
    /// How to refer to this printer in the server.
    pub label: LabelIdentifier,

    /// How to reach this printer?
    ///
    /// Parsed on-demand with `ToSocketAddrs` (i.e. we may do later repeated DNS resolution).
    pub addr: String,

    /// How to refer to this printer for the user.
    #[serde(default)]
    pub display_name: Option<String>,

    #[serde(default)]
    pub calibration: Option<LabelCalibration>,

    #[serde(default)]
    /// If this is not a physical printer, how do we handle it?
    pub virtualization: LabelVirtualization,

    #[serde(default)]
    pub connection: PrinterConnectionSettings,

    /// A unique, stable, identifier for the device. Should be a UUID (v7 recommended).
    pub device_id: Option<uuid::Uuid>,
}

#[derive(Deserialize, Serialize, Default)]
#[serde(deny_unknown_fields, rename_all = "snake_case")]
pub enum LabelVirtualization {
    /// Connect to the printer, and print jobs.
    #[default]
    Physical,
    /// Instead of handling jobs into labels, just wait. Still, create a connection to the printer.
    DropJobs {
        persist: Option<std::path::PathBuf>,
        wait_time: std::time::Duration,
    },
    /// FIXME: not sure, don't rely on a connection at all but still drop jobs.
    ZplOnly {
        dpmm: Option<u32>,
        persist: Option<std::path::PathBuf>,
        wait_time: std::time::Duration,
    },
}

#[derive(Deserialize, Serialize)]
pub struct LabelDimensions {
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

#[derive(Default, Deserialize, Serialize)]
pub struct LabelCalibration {
    /// Offset of the label towards the right (positive width) in mm.
    pub home_x: f32,
    /// Offset of the label from the edge at the end.
    ///
    /// Affects where to cut (automatically), where to peel, where to keep the label for a manual
    /// cut and, likely, so on.
    #[serde(default)]
    pub postaction_y: f32,
}

#[derive(Deserialize, Serialize)]
#[serde(default, deny_unknown_fields, rename_all = "snake_case")]
pub struct PrinterConnectionSettings {
    pub retry_fail: std::time::Duration,

    /// Within an active interval, how often to query device status?
    pub status_report_interval: std::time::Duration,

    /// When no job is active and the connection is dropped, how often to look for the device
    /// anyways?
    pub disinterest_probe_interval: std::time::Duration,

    /// How long to wait when we try to establish a connection?
    pub connect_timeout: std::time::Duration,

    /// How long to wait with nothing todo until we drop the connection?
    pub idle_timeout: std::time::Duration,
}

impl Default for PrinterConnectionSettings {
    fn default() -> Self {
        PrinterConnectionSettings {
            retry_fail: std::time::Duration::from_secs(1),
            status_report_interval: std::time::Duration::from_secs(10),
            disinterest_probe_interval: std::time::Duration::from_secs(60),
            connect_timeout: std::time::Duration::from_secs(1),
            idle_timeout: std::time::Duration::from_secs(60),
        }
    }
}

impl LabelDimensions {
    /// Compare sizes, approximately considering json serialization semantics on either side of
    /// Rust or HTML / JS may not be exactly the same. That is, only compare like 5 digits which is
    /// far too good for measurement anyhow.
    pub fn approx_cmp(&self, other: &Self) -> bool {
        fn to_5digits(lhs: f32, rhs: f32) -> Option<core::cmp::Ordering> {
            // Can underflow but that's fine. An 'eps' of 0.0 is just a very harsh requirement.
            let eps = lhs.abs().max(rhs.abs()) * 2.0f32.powi(-16);
            let diff = lhs - rhs;

            if diff.abs() <= eps {
                Some(core::cmp::Ordering::Equal)
            } else if diff < 0.0 {
                Some(core::cmp::Ordering::Less)
            } else if diff > 0.0 {
                Some(core::cmp::Ordering::Greater)
            } else {
                None
            }
        }

        fn to_5digits_eq(lhs: f32, rhs: f32) -> bool {
            matches!(to_5digits(lhs, rhs), Some(core::cmp::Ordering::Equal))
        }

        let LabelDimensions {
            width,
            height,
            margin_left,
            margin_right,
            margin_top,
            margin_bottom,
        } = *self;

        to_5digits_eq(width, other.width)
            && to_5digits_eq(height, other.height)
            && to_5digits_eq(margin_left, other.margin_left)
            && to_5digits_eq(margin_right, other.margin_right)
            && to_5digits_eq(margin_top, other.margin_top)
            && to_5digits_eq(margin_bottom, other.margin_bottom)
    }
}

impl LabelVirtualization {
    pub fn is_connnected(&self) -> bool {
        matches!(
            self,
            LabelVirtualization::Physical
                | LabelVirtualization::DropJobs { .. },
        )
    }
}

#[derive(Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct TypstJsonTemplate {
    /// Path to the typst file to use as template.
    ///
    /// Implies a project directory, its parent.
    pub path: std::path::PathBuf,
    /// The schema for arguments.
    ///
    /// This is generally an array or an object. The json representation is passed through to typst.
    pub schema: JsonSchema,
}

#[derive(Default, Serialize)]
pub struct JsonSchema(serde_json::Value);

impl JsonSchema {
    pub fn as_validator(&self) -> jsonschema_valid::Config<'_> {
        jsonschema_valid::Config::from_schema(&self.0, None)
            .expect("schema was validated on deserialization")
    }
}

impl<'de> Deserialize<'de> for JsonSchema {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let value = serde_json::Value::deserialize(deserializer)?;
        let mut validation_errors = vec![];

        'validation: {
            let config =
                match jsonschema_valid::Config::from_schema(&value, None) {
                    Ok(v) => v,
                    Err(e) => {
                        validation_errors.push(e);
                        break 'validation;
                    }
                };

            if let Err(iter) = config.validate_schema() {
                validation_errors.extend(iter);
            };
        };

        if !validation_errors.is_empty() {
            return Err(serde::de::Error::custom("Invalid JSON schema"));
        }

        Ok(JsonSchema(value))
    }
}

#[test]
fn validate_dimensions() {
    let lhs = LabelDimensions {
        width: 51.,
        height: 51.,
        margin_left: 1.,
        margin_right: 1.,
        margin_top: 1.,
        margin_bottom: 1.,
    };

    assert!(lhs.approx_cmp(&lhs), "Does not equal itself?");

    assert!(
        !LabelDimensions { width: 50., ..lhs }.approx_cmp(&lhs),
        "Does equal another"
    );

    assert!(
        !LabelDimensions { height: 50., ..lhs }.approx_cmp(&lhs),
        "Does equal another"
    );
}
