//! `hearken qa`: generic audio-capture, transcript, screen-name, and
//! VoiceOver smoke checks for any Hearken game.
//!
//! Nothing about any specific game is built in. Each game describes its own
//! smoke flow in `hearken-qa.json` (or uses the built-in default boot ->
//! screen -> listen -> navigate -> quit sequence) and runs against its own
//! `--agent-server` binary.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::time::Duration;

use serde_json::{json, Value};

const DEFAULT_CONFIG_FILE: &str = "hearken-qa.json";
const DEFAULT_MIN_RMS: f64 = 0.0005;
const DEFAULT_MIN_SECONDS: f64 = 0.25;
const DEFAULT_MIN_SPOKEN: usize = 1;
const DEFAULT_MIN_CHANNELS: u16 = 2;
const DEFAULT_CLIP_THRESHOLD: f64 = 0.999;
const DEFAULT_MAX_PEAK: f64 = 1.0;
const DEFAULT_MAX_CLIPPED_SAMPLES: usize = 32;
const DEFAULT_SILENCE_KEY: &str = "f2";

/// Options for `hearken qa smoke`.
#[derive(Clone, Debug, PartialEq)]
pub struct SmokeOptions {
    pub folder: PathBuf,
    pub config: Option<PathBuf>,
    pub binary: Option<PathBuf>,
    pub out_dir: Option<PathBuf>,
    pub no_audio: bool,
    pub check_screen_names: bool,
    pub check_voiceover: bool,
}

/// Options for `hearken qa screen-names`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScreenNamesOptions {
    pub folder: PathBuf,
    pub trees: Vec<String>,
    pub prefix_trees: Vec<String>,
    pub shared_names: Vec<String>,
    pub list: bool,
}

/// Per-window audio energy and sound-cue assertion for a recording.
#[derive(Clone, Debug, PartialEq)]
pub struct WindowAssertion {
    pub label: Option<String>,
    pub start_seconds: f64,
    pub end_seconds: f64,
    pub min_rms: Option<f64>,
    pub max_rms: Option<f64>,
    pub max_peak: Option<f64>,
    pub min_sound_cues: Option<usize>,
    pub require_sound: Option<String>,
}

/// Options for `hearken qa verify-recording`.
#[derive(Clone, Debug, PartialEq)]
pub struct VerifyRecordingOptions {
    pub target: PathBuf,
    pub min_rms: f64,
    pub min_seconds: f64,
    pub min_spoken: usize,
    pub min_channels: u16,
    pub max_peak: Option<f64>,
    pub max_clipped_samples: Option<usize>,
    pub windows: Vec<WindowAssertion>,
    pub require_silenced: bool,
    pub silence_key: Option<String>,
    pub no_audio: bool,
}

/// Declarative smoke configuration (`hearken-qa.json`).
#[derive(Clone, Debug, PartialEq)]
pub struct SmokeConfig {
    pub binary: Option<String>,
    pub cargo_args: Option<Vec<String>>,
    pub env: BTreeMap<String, String>,
    pub require_audio: bool,
    pub min_rms: f64,
    pub min_seconds: f64,
    pub min_spoken: usize,
    pub min_channels: u16,
    pub max_peak: Option<f64>,
    pub max_clipped_samples: Option<usize>,
    pub silence_key: String,
    pub check_silence_key: bool,
    pub windows: Vec<WindowAssertion>,
    pub require_spoken_per_screen: bool,
    pub check_voiceover: bool,
    pub screen_names: Option<ScreenNamesConfig>,
    pub steps: Vec<SmokeStep>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScreenNamesConfig {
    pub trees: Vec<String>,
    pub prefix_trees: Vec<String>,
    pub shared_names: Vec<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum SmokeStep {
    Wait {
        seconds: f64,
    },
    WaitFor {
        text: String,
        seconds: Option<f64>,
    },
    Press {
        key: String,
        times: Option<u64>,
        settle: Option<f64>,
    },
    Pad {
        button: String,
        how: Option<String>,
        times: Option<u64>,
        settle: Option<f64>,
    },
    Gesture {
        gesture: String,
        lift: Option<bool>,
    },
    Lockstep {
        on: bool,
    },
    Screen,
    Listen,
    AssertScreen {
        equals: Option<String>,
        prefix: Option<String>,
        non_empty: bool,
    },
    AssertSpoken {
        contains: Option<String>,
        non_empty: bool,
    },
    AssertSilenced {
        key: Option<String>,
        settle: Option<f64>,
    },
    Quit,
}

impl Default for SmokeConfig {
    fn default() -> Self {
        Self {
            binary: None,
            cargo_args: None,
            env: BTreeMap::new(),
            require_audio: true,
            min_rms: DEFAULT_MIN_RMS,
            min_seconds: DEFAULT_MIN_SECONDS,
            min_spoken: DEFAULT_MIN_SPOKEN,
            min_channels: DEFAULT_MIN_CHANNELS,
            max_peak: Some(DEFAULT_MAX_PEAK),
            max_clipped_samples: Some(DEFAULT_MAX_CLIPPED_SAMPLES),
            silence_key: DEFAULT_SILENCE_KEY.to_string(),
            check_silence_key: false,
            windows: Vec::new(),
            require_spoken_per_screen: true,
            check_voiceover: false,
            screen_names: None,
            steps: vec![
                SmokeStep::Wait { seconds: 0.5 },
                SmokeStep::AssertScreen {
                    equals: None,
                    prefix: None,
                    non_empty: true,
                },
                SmokeStep::AssertSpoken {
                    contains: None,
                    non_empty: true,
                },
                SmokeStep::Press {
                    key: "down".to_string(),
                    times: None,
                    settle: Some(0.4),
                },
                SmokeStep::AssertSpoken {
                    contains: None,
                    non_empty: true,
                },
                SmokeStep::Quit,
            ],
        }
    }
}

/// Entry point for `hearken qa ...`.
pub fn run(args: &[&str], flags: &[&str]) -> Result<(), String> {
    match args.first().copied() {
        Some("smoke") => {
            let folder = args.get(1).copied();
            if args.len() > 2 {
                return Err(QA_USAGE.to_string());
            }
            let opts = parse_smoke_options(folder, flags)?;
            run_smoke(&opts)
        }
        Some("screen-names") => {
            let folder = args.get(1).copied();
            if args.len() > 2 {
                return Err(QA_USAGE.to_string());
            }
            let opts = parse_screen_names_options(folder, flags)?;
            run_screen_names(&opts)
        }
        Some("verify-recording") => {
            if args.len() != 2 {
                return Err(QA_USAGE.to_string());
            }
            let opts = parse_verify_recording_options(args[1], flags)?;
            let report = verify_recording(&opts)?;
            print_recording_report(&report);
            Ok(())
        }
        _ => Err(QA_USAGE.to_string()),
    }
}

pub const QA_USAGE: &str = "Usage:
  hearken qa smoke [folder] [--config=FILE] [--binary=PATH] [--out=DIR]
                            [--no-audio] [--check-screen-names] [--check-voiceover]
  hearken qa screen-names [folder] [--trees=DIR,...] [--prefix-trees=DIR,...]
                                   [--shared=NAME,...] [--list]
  hearken qa verify-recording <wav-or-log> [--min-rms=FLOAT] [--min-seconds=FLOAT]
                                           [--min-spoken=N] [--min-channels=N]
                                           [--max-peak=FLOAT] [--max-clipped-samples=N]
                                           [--require-silenced] [--silence-key=KEY] [--no-audio]";

fn parse_smoke_options(folder: Option<&str>, flags: &[&str]) -> Result<SmokeOptions, String> {
    let mut opts = SmokeOptions {
        folder: folder
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(".")),
        config: None,
        binary: None,
        out_dir: None,
        no_audio: false,
        check_screen_names: false,
        check_voiceover: false,
    };
    for &flag in flags {
        if let Some(v) = flag.strip_prefix("--config=") {
            if opts.config.is_some() || v.is_empty() {
                return Err(QA_USAGE.to_string());
            }
            opts.config = Some(PathBuf::from(v));
        } else if let Some(v) = flag.strip_prefix("--binary=") {
            if opts.binary.is_some() || v.is_empty() {
                return Err(QA_USAGE.to_string());
            }
            opts.binary = Some(PathBuf::from(v));
        } else if let Some(v) = flag.strip_prefix("--out=") {
            if opts.out_dir.is_some() || v.is_empty() {
                return Err(QA_USAGE.to_string());
            }
            opts.out_dir = Some(PathBuf::from(v));
        } else if flag == "--no-audio" {
            opts.no_audio = true;
        } else if flag == "--check-screen-names" {
            opts.check_screen_names = true;
        } else if flag == "--check-voiceover" {
            opts.check_voiceover = true;
        } else {
            return Err(format!(
                "Unknown flag for hearken qa smoke: {flag}\n{QA_USAGE}"
            ));
        }
    }
    Ok(opts)
}

fn parse_screen_names_options(
    folder: Option<&str>,
    flags: &[&str],
) -> Result<ScreenNamesOptions, String> {
    let mut opts = ScreenNamesOptions {
        folder: folder
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(".")),
        trees: Vec::new(),
        prefix_trees: Vec::new(),
        shared_names: Vec::new(),
        list: false,
    };
    for &flag in flags {
        if let Some(v) = flag.strip_prefix("--trees=") {
            opts.trees = split_csv(v);
        } else if let Some(v) = flag.strip_prefix("--prefix-trees=") {
            opts.prefix_trees = split_csv(v);
        } else if let Some(v) = flag.strip_prefix("--shared=") {
            opts.shared_names = split_csv(v);
        } else if flag == "--list" {
            opts.list = true;
        } else {
            return Err(format!(
                "Unknown flag for hearken qa screen-names: {flag}\n{QA_USAGE}"
            ));
        }
    }
    if opts.trees.is_empty() {
        let cfg_path = opts.folder.join(DEFAULT_CONFIG_FILE);
        if cfg_path.is_file() {
            if let Ok(cfg) = load_smoke_config(&cfg_path) {
                if let Some(sn) = cfg.screen_names {
                    opts.trees = sn.trees;
                    if opts.prefix_trees.is_empty() {
                        opts.prefix_trees = sn.prefix_trees;
                    }
                    if opts.shared_names.is_empty() {
                        opts.shared_names = sn.shared_names;
                    }
                }
            }
        }
    }
    if opts.trees.is_empty() {
        opts.trees = vec!["src".to_string(), "crates".to_string(), "games".to_string()];
    }
    Ok(opts)
}

fn parse_verify_recording_options(
    target: &str,
    flags: &[&str],
) -> Result<VerifyRecordingOptions, String> {
    let mut opts = VerifyRecordingOptions {
        target: PathBuf::from(target),
        min_rms: DEFAULT_MIN_RMS,
        min_seconds: DEFAULT_MIN_SECONDS,
        min_spoken: DEFAULT_MIN_SPOKEN,
        min_channels: DEFAULT_MIN_CHANNELS,
        max_peak: Some(DEFAULT_MAX_PEAK),
        max_clipped_samples: Some(DEFAULT_MAX_CLIPPED_SAMPLES),
        windows: Vec::new(),
        require_silenced: false,
        silence_key: None,
        no_audio: false,
    };
    for &flag in flags {
        if let Some(v) = flag.strip_prefix("--min-rms=") {
            opts.min_rms = v
                .parse::<f64>()
                .map_err(|_| format!("Invalid --min-rms value: {v}"))?;
        } else if let Some(v) = flag.strip_prefix("--min-seconds=") {
            opts.min_seconds = v
                .parse::<f64>()
                .map_err(|_| format!("Invalid --min-seconds value: {v}"))?;
        } else if let Some(v) = flag.strip_prefix("--min-spoken=") {
            opts.min_spoken = v
                .parse::<usize>()
                .map_err(|_| format!("Invalid --min-spoken value: {v}"))?;
        } else if let Some(v) = flag.strip_prefix("--min-channels=") {
            opts.min_channels = v
                .parse::<u16>()
                .map_err(|_| format!("Invalid --min-channels value: {v}"))?;
        } else if let Some(v) = flag.strip_prefix("--max-peak=") {
            opts.max_peak = Some(
                v.parse::<f64>()
                    .map_err(|_| format!("Invalid --max-peak value: {v}"))?,
            );
        } else if let Some(v) = flag.strip_prefix("--max-clipped-samples=") {
            opts.max_clipped_samples = Some(
                v.parse::<usize>()
                    .map_err(|_| format!("Invalid --max-clipped-samples value: {v}"))?,
            );
        } else if flag == "--require-silenced" {
            opts.require_silenced = true;
        } else if let Some(v) = flag.strip_prefix("--silence-key=") {
            opts.require_silenced = true;
            opts.silence_key = Some(v.to_string());
        } else if flag == "--no-audio" {
            opts.no_audio = true;
        } else {
            return Err(format!(
                "Unknown flag for hearken qa verify-recording: {flag}\n{QA_USAGE}"
            ));
        }
    }
    Ok(opts)
}

fn split_csv(input: &str) -> Vec<String> {
    input
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string)
        .collect()
}

/// Loads a `hearken-qa.json` file into a [`SmokeConfig`].
pub fn load_smoke_config(path: &Path) -> Result<SmokeConfig, String> {
    let raw =
        fs::read_to_string(path).map_err(|e| format!("Could not read {}: {e}", path.display()))?;
    parse_smoke_config_str(&raw).map_err(|e| format!("{}: {e}", path.display()))
}

pub fn parse_smoke_config_str(raw: &str) -> Result<SmokeConfig, String> {
    let val: Value = serde_json::from_str(raw).map_err(|e| format!("invalid JSON: {e}"))?;
    let obj = val
        .as_object()
        .ok_or_else(|| "top-level config must be a JSON object".to_string())?;

    let mut cfg = SmokeConfig::default();
    if let Some(b) = obj.get("binary") {
        if !b.is_null() {
            cfg.binary = Some(
                b.as_str()
                    .ok_or_else(|| "`binary` must be a string or null".to_string())?
                    .to_string(),
            );
        }
    }
    if let Some(args) = obj.get("cargo_args") {
        if !args.is_null() {
            let arr = args
                .as_array()
                .ok_or_else(|| "`cargo_args` must be an array of strings".to_string())?;
            cfg.cargo_args = Some(
                arr.iter()
                    .map(|v| {
                        v.as_str()
                            .map(ToString::to_string)
                            .ok_or_else(|| "`cargo_args` entries must be strings".to_string())
                    })
                    .collect::<Result<Vec<_>, _>>()?,
            );
        }
    }
    if let Some(env_val) = obj.get("env") {
        let map = env_val
            .as_object()
            .ok_or_else(|| "`env` must be an object of string pairs".to_string())?;
        for (k, v) in map {
            let s = v
                .as_str()
                .ok_or_else(|| format!("`env.{k}` must be a string"))?;
            cfg.env.insert(k.clone(), s.to_string());
        }
    }
    if let Some(v) = obj.get("require_audio") {
        cfg.require_audio = v
            .as_bool()
            .ok_or_else(|| "`require_audio` must be a boolean".to_string())?;
    }
    if let Some(v) = obj.get("min_rms") {
        cfg.min_rms = v
            .as_f64()
            .ok_or_else(|| "`min_rms` must be a number".to_string())?;
    }
    if let Some(v) = obj.get("min_seconds") {
        cfg.min_seconds = v
            .as_f64()
            .ok_or_else(|| "`min_seconds` must be a number".to_string())?;
    }
    if let Some(v) = obj.get("min_spoken") {
        cfg.min_spoken =
            v.as_u64()
                .ok_or_else(|| "`min_spoken` must be an integer".to_string())? as usize;
    }
    if let Some(v) = obj.get("min_channels") {
        cfg.min_channels =
            v.as_u64()
                .ok_or_else(|| "`min_channels` must be an integer".to_string())? as u16;
    }
    if let Some(v) = obj.get("max_peak") {
        if v.is_null() {
            cfg.max_peak = None;
        } else {
            cfg.max_peak = Some(
                v.as_f64()
                    .ok_or_else(|| "`max_peak` must be a number or null".to_string())?,
            );
        }
    }
    if let Some(v) = obj.get("max_clipped_samples") {
        if v.is_null() {
            cfg.max_clipped_samples = None;
        } else {
            cfg.max_clipped_samples = Some(
                v.as_u64()
                    .ok_or_else(|| "`max_clipped_samples` must be an integer or null".to_string())?
                    as usize,
            );
        }
    }
    let mut explicit_silence_key = false;
    if let Some(v) = obj.get("silence_key") {
        if !v.is_null() {
            cfg.silence_key = v
                .as_str()
                .ok_or_else(|| "`silence_key` must be a string or null".to_string())?
                .to_string();
            explicit_silence_key = true;
        }
    }
    if let Some(v) = obj.get("check_silence_key") {
        cfg.check_silence_key = v
            .as_bool()
            .ok_or_else(|| "`check_silence_key` must be a boolean".to_string())?;
    } else if explicit_silence_key {
        cfg.check_silence_key = true;
    }
    if let Some(windows_val) = obj.get("windows") {
        let arr = windows_val
            .as_array()
            .ok_or_else(|| "`windows` must be an array".to_string())?;
        cfg.windows = arr
            .iter()
            .enumerate()
            .map(|(i, w)| parse_window_assertion(w).map_err(|e| format!("windows[{i}]: {e}")))
            .collect::<Result<Vec<_>, _>>()?;
    }
    if let Some(v) = obj.get("require_spoken_per_screen") {
        cfg.require_spoken_per_screen = v
            .as_bool()
            .ok_or_else(|| "`require_spoken_per_screen` must be a boolean".to_string())?;
    }
    if let Some(v) = obj.get("check_voiceover") {
        cfg.check_voiceover = v
            .as_bool()
            .ok_or_else(|| "`check_voiceover` must be a boolean".to_string())?;
    }
    if let Some(sn_val) = obj.get("screen_names") {
        if !sn_val.is_null() {
            let sn = sn_val
                .as_object()
                .ok_or_else(|| "`screen_names` must be an object".to_string())?;
            let trees = string_array(sn.get("trees"), "screen_names.trees")?.unwrap_or_else(|| {
                vec!["src".to_string(), "crates".to_string(), "games".to_string()]
            });
            let prefix_trees = string_array(sn.get("prefix_trees"), "screen_names.prefix_trees")?
                .unwrap_or_default();
            let shared_names = string_array(sn.get("shared_names"), "screen_names.shared_names")?
                .unwrap_or_default();
            cfg.screen_names = Some(ScreenNamesConfig {
                trees,
                prefix_trees,
                shared_names,
            });
        }
    }
    if let Some(steps_val) = obj.get("steps") {
        let arr = steps_val
            .as_array()
            .ok_or_else(|| "`steps` must be an array".to_string())?;
        cfg.steps = arr
            .iter()
            .enumerate()
            .map(|(i, s)| parse_step(s).map_err(|e| format!("steps[{i}]: {e}")))
            .collect::<Result<Vec<_>, _>>()?;
    }
    Ok(cfg)
}

fn string_array(val: Option<&Value>, field: &str) -> Result<Option<Vec<String>>, String> {
    let Some(val) = val else {
        return Ok(None);
    };
    let arr = val
        .as_array()
        .ok_or_else(|| format!("`{field}` must be an array of strings"))?;
    let mut out = Vec::with_capacity(arr.len());
    for item in arr {
        let s = item
            .as_str()
            .ok_or_else(|| format!("`{field}` entries must be strings"))?;
        out.push(s.to_string());
    }
    Ok(Some(out))
}

fn parse_step(val: &Value) -> Result<SmokeStep, String> {
    let obj = val
        .as_object()
        .ok_or_else(|| "step must be a JSON object".to_string())?;
    let action = obj
        .get("action")
        .and_then(Value::as_str)
        .ok_or_else(|| "step is missing string field `action`".to_string())?;
    match action {
        "wait" => Ok(SmokeStep::Wait {
            seconds: obj
                .get("seconds")
                .and_then(Value::as_f64)
                .ok_or_else(|| "`wait` requires numeric `seconds`".to_string())?,
        }),
        "wait_for" => Ok(SmokeStep::WaitFor {
            text: obj
                .get("text")
                .and_then(Value::as_str)
                .ok_or_else(|| "`wait_for` requires string `text`".to_string())?
                .to_string(),
            seconds: obj.get("seconds").and_then(Value::as_f64),
        }),
        "press" => Ok(SmokeStep::Press {
            key: obj
                .get("key")
                .and_then(Value::as_str)
                .ok_or_else(|| "`press` requires string `key`".to_string())?
                .to_string(),
            times: obj.get("times").and_then(Value::as_u64),
            settle: obj.get("settle").and_then(Value::as_f64),
        }),
        "pad" => Ok(SmokeStep::Pad {
            button: obj
                .get("button")
                .and_then(Value::as_str)
                .ok_or_else(|| "`pad` requires string `button`".to_string())?
                .to_string(),
            how: obj
                .get("how")
                .and_then(Value::as_str)
                .map(ToString::to_string),
            times: obj.get("times").and_then(Value::as_u64),
            settle: obj.get("settle").and_then(Value::as_f64),
        }),
        "gesture" => Ok(SmokeStep::Gesture {
            gesture: obj
                .get("gesture")
                .and_then(Value::as_str)
                .ok_or_else(|| "`gesture` requires string `gesture`".to_string())?
                .to_string(),
            lift: obj.get("lift").and_then(Value::as_bool),
        }),
        "lockstep" => Ok(SmokeStep::Lockstep {
            on: obj
                .get("on")
                .and_then(Value::as_bool)
                .ok_or_else(|| "`lockstep` requires boolean `on`".to_string())?,
        }),
        "screen" => Ok(SmokeStep::Screen),
        "listen" => Ok(SmokeStep::Listen),
        "assert_screen" => Ok(SmokeStep::AssertScreen {
            equals: obj
                .get("equals")
                .and_then(Value::as_str)
                .map(ToString::to_string),
            prefix: obj
                .get("prefix")
                .and_then(Value::as_str)
                .map(ToString::to_string),
            non_empty: obj
                .get("non_empty")
                .and_then(Value::as_bool)
                .unwrap_or(true),
        }),
        "assert_spoken" => Ok(SmokeStep::AssertSpoken {
            contains: obj
                .get("contains")
                .and_then(Value::as_str)
                .map(ToString::to_string),
            non_empty: obj
                .get("non_empty")
                .and_then(Value::as_bool)
                .unwrap_or(true),
        }),
        "assert_silenced" => Ok(SmokeStep::AssertSilenced {
            key: obj
                .get("key")
                .and_then(Value::as_str)
                .map(ToString::to_string),
            settle: obj.get("settle").and_then(Value::as_f64),
        }),
        "quit" => Ok(SmokeStep::Quit),
        other => Err(format!("unknown step action `{other}`")),
    }
}

fn parse_window_assertion(val: &Value) -> Result<WindowAssertion, String> {
    let obj = val
        .as_object()
        .ok_or_else(|| "window assertion must be a JSON object".to_string())?;
    let start_seconds = obj
        .get("start_seconds")
        .and_then(Value::as_f64)
        .ok_or_else(|| "window assertion requires numeric `start_seconds`".to_string())?;
    let end_seconds = obj
        .get("end_seconds")
        .and_then(Value::as_f64)
        .ok_or_else(|| "window assertion requires numeric `end_seconds`".to_string())?;
    if !start_seconds.is_finite()
        || !end_seconds.is_finite()
        || start_seconds < 0.0
        || end_seconds <= start_seconds
    {
        return Err(format!(
            "invalid window range [{start_seconds}, {end_seconds}]"
        ));
    }
    Ok(WindowAssertion {
        label: obj
            .get("label")
            .and_then(Value::as_str)
            .map(ToString::to_string),
        start_seconds,
        end_seconds,
        min_rms: obj.get("min_rms").and_then(Value::as_f64),
        max_rms: obj.get("max_rms").and_then(Value::as_f64),
        max_peak: obj.get("max_peak").and_then(Value::as_f64),
        min_sound_cues: obj
            .get("min_sound_cues")
            .and_then(Value::as_u64)
            .map(|n| n as usize),
        require_sound: obj
            .get("require_sound")
            .and_then(Value::as_str)
            .map(ToString::to_string),
    })
}

// ---------------------------------------------------------------------------
// Static screen-name checker (generalized from Wicket's check_screen_names.py)
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiscoveredScreen {
    pub name: Option<String>,
    pub path: PathBuf,
    pub type_name: String,
    pub tree: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScreenNamesReport {
    pub screens: Vec<DiscoveredScreen>,
    pub errors: Vec<String>,
}

pub fn run_screen_names(opts: &ScreenNamesOptions) -> Result<(), String> {
    let report = check_screen_names(opts)?;
    if opts.list {
        for s in &report.screens {
            let rel = s.path.strip_prefix(&opts.folder).unwrap_or(&s.path);
            let label = s.name.as_deref().unwrap_or("<dynamic>");
            println!("{label:<32} {} ({})", rel.display(), s.type_name);
        }
    }
    if !report.errors.is_empty() {
        return Err(format!(
            "Screen name check failed ({} error(s)):\n  - {}",
            report.errors.len(),
            report.errors.join("\n  - ")
        ));
    }
    let resolved = report.screens.iter().filter(|s| s.name.is_some()).count();
    println!(
        "Screen name check passed: {} screens checked ({resolved} static names).",
        report.screens.len()
    );
    Ok(())
}

pub fn check_screen_names(opts: &ScreenNamesOptions) -> Result<ScreenNamesReport, String> {
    let mut screens = Vec::new();
    let mut const_cache: HashMap<PathBuf, HashMap<String, String>> = HashMap::new();

    for tree in &opts.trees {
        let base = opts.folder.join(tree);
        if !base.is_dir() {
            continue;
        }
        let mut rs_files = Vec::new();
        collect_rs_files(&base, &mut rs_files);
        rs_files.sort();
        for path in rs_files {
            if path.components().any(|c| c.as_os_str() == "tests") {
                continue;
            }
            let Ok(raw) = fs::read_to_string(&path) else {
                continue;
            };
            let cleaned = strip_comments_and_tests(&raw);
            let macros = find_naming_macros(&cleaned);
            for (ty, body) in find_state_or_menu_impls(&cleaned) {
                let names =
                    extract_names_from_impl(&body, &cleaned, &path, &macros, &mut const_cache);
                if names.is_empty() {
                    screens.push(DiscoveredScreen {
                        name: None,
                        path: path.clone(),
                        type_name: ty,
                        tree: tree.clone(),
                    });
                } else {
                    for name in names {
                        screens.push(DiscoveredScreen {
                            name: Some(name),
                            path: path.clone(),
                            type_name: ty.clone(),
                            tree: tree.clone(),
                        });
                    }
                }
            }
        }
    }

    let shared: HashSet<&str> = opts.shared_names.iter().map(String::as_str).collect();
    let prefix_trees: HashSet<&str> = opts.prefix_trees.iter().map(String::as_str).collect();
    let mut seen: HashMap<String, Vec<String>> = HashMap::new();
    let mut errors = Vec::new();

    for screen in &screens {
        let rel = screen
            .path
            .strip_prefix(&opts.folder)
            .unwrap_or(&screen.path)
            .display()
            .to_string();
        let Some(name) = &screen.name else {
            continue;
        };
        if name.trim().is_empty() {
            errors.push(format!(
                "{rel} ({}): screen name is empty",
                screen.type_name
            ));
            continue;
        }
        if prefix_trees.contains(screen.tree.as_str()) && !shared.contains(name.as_str()) {
            if let Ok(sub) = screen.path.strip_prefix(opts.folder.join(&screen.tree)) {
                if let Some(first) = sub.components().next() {
                    let expected_prefix = first.as_os_str().to_string_lossy().replace('-', "_");
                    let ok = name == &expected_prefix
                        || name.starts_with(&format!("{expected_prefix}_"));
                    if !ok {
                        errors.push(format!(
                            "{rel} ({}): screen name `{name}` must start with `{expected_prefix}_`",
                            screen.type_name
                        ));
                    }
                }
            }
        }
        if !shared.contains(name.as_str()) {
            seen.entry(name.clone())
                .or_default()
                .push(format!("{rel} ({})", screen.type_name));
        }
    }

    for (name, places) in &seen {
        if places.len() > 1 {
            errors.push(format!(
                "duplicate screen name `{name}` in: {}",
                places.join(", ")
            ));
        }
    }

    errors.sort();
    Ok(ScreenNamesReport { screens, errors })
}

fn collect_rs_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        if ft.is_symlink() {
            continue;
        }
        let path = entry.path();
        if ft.is_dir() {
            let name = entry.file_name();
            if name == "target" || name == ".git" {
                continue;
            }
            collect_rs_files(&path, out);
        } else if ft.is_file() && path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

fn find_matching_brace(text: &str, open_idx: usize) -> usize {
    let bytes = text.as_bytes();
    let mut depth = 0usize;
    let mut i = open_idx;
    while i < bytes.len() {
        match bytes[i] {
            b'"' => {
                i += 1;
                while i < bytes.len() {
                    if bytes[i] == b'\\' {
                        i += 2;
                        continue;
                    }
                    if bytes[i] == b'"' {
                        break;
                    }
                    i += 1;
                }
            }
            b'{' => depth += 1,
            b'}' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return i;
                }
            }
            _ => {}
        }
        i += 1;
    }
    bytes.len().saturating_sub(1)
}

fn strip_comments_and_tests(raw: &str) -> String {
    let mut no_comments = String::with_capacity(raw.len());
    for line in raw.lines() {
        let mut in_str = false;
        let mut escaped = false;
        let bytes = line.as_bytes();
        let mut cut = bytes.len();
        let mut i = 0;
        while i < bytes.len() {
            let b = bytes[i];
            if in_str {
                if escaped {
                    escaped = false;
                } else if b == b'\\' {
                    escaped = true;
                } else if b == b'"' {
                    in_str = false;
                }
            } else if b == b'"' {
                in_str = true;
            } else if b == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'/' {
                cut = i;
                break;
            }
            i += 1;
        }
        no_comments.push_str(&line[..cut]);
        no_comments.push('\n');
    }

    let mut result = no_comments;
    while let Some(pos) = result.find("#[cfg(test)]") {
        let after = &result[pos + "#[cfg(test)]".len()..];
        let trimmed = after.trim_start();
        let ws = after.len() - trimmed.len();
        let mod_start = pos + "#[cfg(test)]".len() + ws;
        if let Some(rest) = trimmed
            .strip_prefix("mod ")
            .or_else(|| trimmed.strip_prefix("pub mod "))
        {
            if let Some(brace_rel) = rest.find('{') {
                let open = mod_start + (trimmed.len() - rest.len()) + brace_rel;
                let close = find_matching_brace(&result, open);
                result.replace_range(pos..=close, "");
                continue;
            }
        }
        result.replace_range(pos..pos + "#[cfg(test)]".len(), "");
    }
    result
}

fn find_naming_macros(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cursor = 0;
    while let Some(rel) = text[cursor..].find("macro_rules!") {
        let pos = cursor + rel + "macro_rules!".len();
        let rest = text[pos..].trim_start();
        let ws = text[pos..].len() - rest.len();
        let name_end = rest
            .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
            .unwrap_or(rest.len());
        let name = &rest[..name_end];
        let after_name = &rest[name_end..];
        if let Some(brace_rel) = after_name.find('{') {
            let open = pos + ws + name_end + brace_rel;
            let close = find_matching_brace(text, open);
            if text[open..=close].contains("fn name(&self) -> &'static str") && !name.is_empty() {
                out.push(name.to_string());
            }
            cursor = close + 1;
        } else {
            break;
        }
    }
    out
}

fn find_state_or_menu_impls(text: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let bytes = text.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let Some(rel) = text[i..].find("impl") else {
            break;
        };
        let pos = i + rel;
        let prev_ok = pos == 0 || !is_ident_char(bytes[pos - 1]);
        let next_idx = pos + 4;
        let next_ok = next_idx < bytes.len()
            && (bytes[next_idx].is_ascii_whitespace() || bytes[next_idx] == b'<');
        if !prev_ok || !next_ok {
            i = next_idx;
            continue;
        }
        let Some(brace_rel) = text[next_idx..].find('{') else {
            break;
        };
        let open = next_idx + brace_rel;
        let header = text[next_idx..open].trim();
        let close = find_matching_brace(text, open);
        if let Some(ty) = parse_state_or_menu_header(header) {
            out.push((ty, text[open + 1..close].to_string()));
        }
        i = close + 1;
    }
    out
}

fn is_ident_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

fn parse_state_or_menu_header(header: &str) -> Option<String> {
    let without_generics = if header.starts_with('<') {
        let mut depth = 0usize;
        let mut end = None;
        for (idx, ch) in header.char_indices() {
            match ch {
                '<' => depth += 1,
                '>' => {
                    depth = depth.saturating_sub(1);
                    if depth == 0 {
                        end = Some(idx + 1);
                        break;
                    }
                }
                _ => {}
            }
        }
        header[end?..].trim()
    } else {
        header
    };

    let (trait_part, rest) = without_generics.split_once(" for ")?;
    let trait_base = trait_part
        .trim()
        .split('<')
        .next()?
        .rsplit("::")
        .next()?
        .trim();
    if trait_base != "State" && trait_base != "Menu" {
        return None;
    }
    let ty = rest
        .trim()
        .split(|c: char| c.is_whitespace() || c == '<')
        .next()?
        .trim();
    if ty.is_empty() {
        return None;
    }
    Some(ty.to_string())
}

fn extract_names_from_impl(
    body: &str,
    file_text: &str,
    path: &Path,
    macros: &[String],
    const_cache: &mut HashMap<PathBuf, HashMap<String, String>>,
) -> Vec<String> {
    if let Some(fn_pos) = body.find("fn name(") {
        if let Some(brace_rel) = body[fn_pos..].find('{') {
            let open = fn_pos + brace_rel;
            let close = find_matching_brace(body, open);
            let expr = body[open + 1..close].trim();
            return resolve_name_expr(expr, file_text, path, const_cache);
        }
    }
    for m in macros {
        let needle = format!("{m}!");
        if let Some(pos) = body.find(&needle) {
            let rest = &body[pos + needle.len()..];
            if let Some(open) = rest.find('(') {
                if let Some(close) = rest[open + 1..].find(')') {
                    let lits = extract_string_literals(&rest[open + 1..open + 1 + close]);
                    if let Some(last) = lits.into_iter().last() {
                        return vec![last];
                    }
                }
            }
        }
    }
    Vec::new()
}

fn resolve_name_expr(
    expr: &str,
    file_text: &str,
    path: &Path,
    const_cache: &mut HashMap<PathBuf, HashMap<String, String>>,
) -> Vec<String> {
    let trimmed = expr.trim().trim_end_matches(';').trim();
    let lits = extract_string_literals(trimmed);
    if !lits.is_empty() {
        return lits;
    }
    if trimmed
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == ':')
        && !trimmed.is_empty()
    {
        let ident = trimmed.rsplit("::").next().unwrap_or(trimmed);
        if let Some(val) = find_const_in_text(file_text, ident) {
            return vec![val];
        }
        let crate_root = find_crate_root(path);
        let consts = const_cache.entry(crate_root.clone()).or_insert_with(|| {
            let mut map = HashMap::new();
            let mut files = Vec::new();
            collect_rs_files(&crate_root, &mut files);
            for f in files {
                if f.components().any(|c| c.as_os_str() == "tests") {
                    continue;
                }
                if let Ok(raw) = fs::read_to_string(&f) {
                    let cleaned = strip_comments_and_tests(&raw);
                    collect_consts(&cleaned, &mut map);
                }
            }
            map
        });
        if let Some(val) = consts.get(ident) {
            return vec![val.clone()];
        }
    }
    Vec::new()
}

fn find_crate_root(path: &Path) -> PathBuf {
    let mut cur = path.parent().unwrap_or(path);
    while let Some(parent) = cur.parent() {
        if cur.file_name().is_some_and(|n| n == "src") {
            return parent.to_path_buf();
        }
        cur = parent;
    }
    path.parent().unwrap_or(path).to_path_buf()
}

fn collect_consts(text: &str, out: &mut HashMap<String, String>) {
    for line in text.lines() {
        let trimmed = line.trim();
        let Some(rest) = trimmed
            .strip_prefix("pub const ")
            .or_else(|| trimmed.strip_prefix("pub(crate) const "))
            .or_else(|| trimmed.strip_prefix("const "))
        else {
            continue;
        };
        let Some((name, after_colon)) = rest.split_once(':') else {
            continue;
        };
        let name = name.trim();
        let Some((ty, val)) = after_colon.split_once('=') else {
            continue;
        };
        if !ty.contains("str") {
            continue;
        }
        let lits = extract_string_literals(val);
        if lits.len() == 1 {
            out.insert(name.to_string(), lits[0].clone());
        }
    }
}

fn find_const_in_text(text: &str, ident: &str) -> Option<String> {
    let mut map = HashMap::new();
    collect_consts(text, &mut map);
    map.remove(ident)
}

fn extract_string_literals(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let bytes = text.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'"' {
            i += 1;
            let mut s = String::new();
            while i < bytes.len() && bytes[i] != b'"' {
                if bytes[i] == b'\\' && i + 1 < bytes.len() {
                    i += 1;
                }
                s.push(bytes[i] as char);
                i += 1;
            }
            out.push(s);
        }
        i += 1;
    }
    out
}

// ---------------------------------------------------------------------------
// Recording verification (WAV stereo PCM + paired timed transcript log)
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq)]
pub struct WavMetrics {
    pub channels: u16,
    pub sample_rate: u32,
    pub bits_per_sample: u16,
    pub duration_seconds: f64,
    pub rms: f64,
    pub peak: f64,
    pub clipped_samples: usize,
    pub non_finite_samples: usize,
}

#[derive(Clone, Debug, PartialEq)]
pub struct WindowWavMetrics {
    pub rms: f64,
    pub peak: f64,
    pub sample_count: usize,
}

#[derive(Clone, Debug, PartialEq)]
pub struct LogMetrics {
    pub spoken_lines: usize,
    pub sound_cues: usize,
    pub total_events: usize,
    pub speech_main: usize,
    pub speech_event: usize,
    pub speech_commentary: usize,
    pub speech_interrupts: usize,
    pub speech_queued: usize,
    pub speech_silenced: usize,
    pub sound_events: Vec<(f64, String)>,
    pub key_down_events: Vec<(usize, f64, String)>,
    pub silenced_times: Vec<(usize, f64)>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct RecordingReport {
    pub wav_path: Option<PathBuf>,
    pub log_path: PathBuf,
    pub wav: Option<WavMetrics>,
    pub log: LogMetrics,
}

pub fn verify_recording(opts: &VerifyRecordingOptions) -> Result<RecordingReport, String> {
    let stem = opts.target.with_extension("");
    let wav_path = stem.with_extension("wav");
    let log_path = stem.with_extension("log");

    let log_metrics = analyze_recording_log(&log_path)?;
    if log_metrics.spoken_lines < opts.min_spoken {
        return Err(format!(
            "{}: expected at least {} spoken line(s) (`said:`), found {}",
            log_path.display(),
            opts.min_spoken,
            log_metrics.spoken_lines
        ));
    }

    if opts.require_silenced {
        if log_metrics.speech_silenced == 0 {
            return Err(format!(
                "{}: expected speech silence event (`speech: silenced`), found none",
                log_path.display()
            ));
        }
        if let Some(key) = &opts.silence_key {
            let wanted = key.to_lowercase();
            let presses: Vec<(usize, f64)> = log_metrics
                .key_down_events
                .iter()
                .filter(|(_, _, k)| k.to_lowercase() == wanted)
                .map(|(idx, t, _)| (*idx, *t))
                .collect();
            if presses.is_empty() {
                return Err(format!(
                    "{}: silence key `{key}` was never pressed in the recording log",
                    log_path.display()
                ));
            }
            const MAX_SILENCE_RESPONSE_SECONDS: f64 = 0.5;
            let silenced_after = presses.iter().any(|&(key_idx, t_key)| {
                log_metrics.silenced_times.iter().any(|&(sil_idx, t_sil)| {
                    sil_idx > key_idx
                        && t_sil + 1e-6 >= t_key
                        && t_sil <= t_key + MAX_SILENCE_RESPONSE_SECONDS
                })
            });
            if !silenced_after {
                return Err(format!(
                    "{}: silence key `{key}` pressed at {:.3}s did not trigger `speech: silenced` within {MAX_SILENCE_RESPONSE_SECONDS:.2}s",
                    log_path.display(),
                    presses[0].1
                ));
            }
        }
    }

    let (wav, window_wavs) = if opts.no_audio {
        (None, Vec::new())
    } else {
        let (metrics, win_metrics) = analyze_wav_with_windows(&wav_path, &opts.windows)?;
        if metrics.channels < opts.min_channels {
            return Err(format!(
                "{}: expected at least {} audio channel(s), found {}",
                wav_path.display(),
                opts.min_channels,
                metrics.channels
            ));
        }
        if metrics.duration_seconds < opts.min_seconds {
            return Err(format!(
                "{}: recording too short ({:.3}s < {:.3}s)",
                wav_path.display(),
                metrics.duration_seconds,
                opts.min_seconds
            ));
        }
        if metrics.peak <= 0.0 || metrics.rms < opts.min_rms {
            return Err(format!(
                "{}: recording appears silent (rms={:.6}, peak={:.6}, min_rms={:.6})",
                wav_path.display(),
                metrics.rms,
                metrics.peak,
                opts.min_rms
            ));
        }
        if let Some(max_peak) = opts.max_peak {
            if metrics.peak > max_peak {
                return Err(format!(
                    "{}: audio peak clipped ({:.6} > max_peak {:.6})",
                    wav_path.display(),
                    metrics.peak,
                    max_peak
                ));
            }
        }
        if let Some(max_clipped) = opts.max_clipped_samples {
            if metrics.clipped_samples > max_clipped {
                return Err(format!(
                    "{}: audio clipped ({} sample(s) >= {:.3} > max_clipped_samples {})",
                    wav_path.display(),
                    metrics.clipped_samples,
                    DEFAULT_CLIP_THRESHOLD,
                    max_clipped
                ));
            }
        }
        (Some(metrics), win_metrics)
    };

    for (idx, win) in opts.windows.iter().enumerate() {
        let tag = win
            .label
            .as_deref()
            .map(|l| format!("window `{l}`"))
            .unwrap_or_else(|| format!("windows[{idx}]"));
        if let Some(wm) = window_wavs.get(idx) {
            if wm.sample_count == 0 {
                return Err(format!(
                    "{}: {tag} [{:.2}s..{:.2}s] contains no audio frames",
                    wav_path.display(),
                    win.start_seconds,
                    win.end_seconds
                ));
            }
            if let Some(min_rms) = win.min_rms {
                if wm.rms < min_rms {
                    return Err(format!(
                        "{}: {tag} [{:.2}s..{:.2}s] RMS too low ({:.6} < {:.6})",
                        wav_path.display(),
                        win.start_seconds,
                        win.end_seconds,
                        wm.rms,
                        min_rms
                    ));
                }
            }
            if let Some(max_rms) = win.max_rms {
                if wm.rms > max_rms {
                    return Err(format!(
                        "{}: {tag} [{:.2}s..{:.2}s] RMS too high ({:.6} > {:.6})",
                        wav_path.display(),
                        win.start_seconds,
                        win.end_seconds,
                        wm.rms,
                        max_rms
                    ));
                }
            }
            if let Some(max_peak) = win.max_peak {
                if wm.peak > max_peak {
                    return Err(format!(
                        "{}: {tag} [{:.2}s..{:.2}s] peak too high ({:.6} > {:.6})",
                        wav_path.display(),
                        win.start_seconds,
                        win.end_seconds,
                        wm.peak,
                        max_peak
                    ));
                }
            }
        }
        let cues_in_window: Vec<&str> = log_metrics
            .sound_events
            .iter()
            .filter(|(t, _)| *t >= win.start_seconds && *t <= win.end_seconds)
            .map(|(_, desc)| desc.as_str())
            .collect();
        if let Some(min_cues) = win.min_sound_cues {
            if cues_in_window.len() < min_cues {
                return Err(format!(
                    "{}: {tag} [{:.2}s..{:.2}s] expected at least {} sound cue(s), found {}",
                    log_path.display(),
                    win.start_seconds,
                    win.end_seconds,
                    min_cues,
                    cues_in_window.len()
                ));
            }
        }
        if let Some(req) = &win.require_sound {
            let needle = req.to_lowercase();
            if !cues_in_window
                .iter()
                .any(|c| c.to_lowercase().contains(&needle))
            {
                return Err(format!(
                    "{}: {tag} [{:.2}s..{:.2}s] missing required sound cue matching `{req}` (saw: {:?})",
                    log_path.display(),
                    win.start_seconds,
                    win.end_seconds,
                    cues_in_window
                ));
            }
        }
    }

    Ok(RecordingReport {
        wav_path: if opts.no_audio { None } else { Some(wav_path) },
        log_path,
        wav,
        log: log_metrics,
    })
}

pub fn analyze_recording_log(path: &Path) -> Result<LogMetrics, String> {
    let raw = fs::read_to_string(path)
        .map_err(|e| format!("Could not read recording log {}: {e}", path.display()))?;
    let mut spoken_lines = 0usize;
    let mut sound_cues = 0usize;
    let mut total_events = 0usize;
    let mut speech_main = 0usize;
    let mut speech_event = 0usize;
    let mut speech_commentary = 0usize;
    let mut speech_interrupts = 0usize;
    let mut speech_queued = 0usize;
    let mut speech_silenced = 0usize;
    let mut sound_events = Vec::new();
    let mut key_down_events = Vec::new();
    let mut silenced_times = Vec::new();

    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        total_events += 1;
        let (ts, body) = if let Some(rest) = trimmed.strip_prefix('[') {
            if let Some((t_str, body)) = rest.split_once(']') {
                (t_str.trim().parse::<f64>().unwrap_or(0.0), body.trim())
            } else {
                (0.0, trimmed)
            }
        } else {
            (0.0, trimmed)
        };

        if let Some(said) = body.strip_prefix("said:") {
            if !said.trim().is_empty() {
                spoken_lines += 1;
            }
        } else if let Some(sound) = body.strip_prefix("sound:") {
            sound_cues += 1;
            sound_events.push((ts, sound.trim().to_string()));
        } else if let Some(speech) = body.strip_prefix("speech:") {
            let speech = speech.trim();
            if speech == "silenced" {
                speech_silenced += 1;
                silenced_times.push((total_events, ts));
            } else {
                for tok in speech.split_whitespace() {
                    if let Some(ch) = tok.strip_prefix("channel=") {
                        match ch {
                            "main" => speech_main += 1,
                            "event" => speech_event += 1,
                            "commentary" => speech_commentary += 1,
                            _ => {}
                        }
                    } else if let Some(intr) = tok.strip_prefix("interrupt=") {
                        if intr == "true" {
                            speech_interrupts += 1;
                        } else if intr == "false" {
                            speech_queued += 1;
                        }
                    }
                }
            }
        } else if let Some(key_rest) = body.strip_prefix("key:") {
            let parts: Vec<&str> = key_rest.split_whitespace().collect();
            if parts.len() >= 3 && parts[1] == "down" {
                key_down_events.push((total_events, ts, parts[2].to_string()));
            }
        } else if let Some((_, key_name)) = body.split_once("key down:") {
            let k = key_name.trim();
            if !k.is_empty() {
                key_down_events.push((total_events, ts, k.to_string()));
            }
        }
    }
    Ok(LogMetrics {
        spoken_lines,
        sound_cues,
        total_events,
        speech_main,
        speech_event,
        speech_commentary,
        speech_interrupts,
        speech_queued,
        speech_silenced,
        sound_events,
        key_down_events,
        silenced_times,
    })
}

#[allow(dead_code)]
pub fn analyze_wav(path: &Path) -> Result<WavMetrics, String> {
    let (metrics, _) = analyze_wav_with_windows(path, &[])?;
    Ok(metrics)
}

fn analyze_wav_with_windows(
    path: &Path,
    windows: &[WindowAssertion],
) -> Result<(WavMetrics, Vec<WindowWavMetrics>), String> {
    let data =
        fs::read(path).map_err(|e| format!("Could not read WAV file {}: {e}", path.display()))?;
    if data.len() < 44 || &data[0..4] != b"RIFF" || &data[8..12] != b"WAVE" {
        return Err(format!("{}: not a valid RIFF/WAVE file", path.display()));
    }

    let mut format_tag = None;
    let mut channels = None;
    let mut sample_rate = None;
    let mut bits_per_sample = None;
    let mut pcm_data: Option<&[u8]> = None;

    let mut offset = 12usize;
    while offset + 8 <= data.len() {
        let chunk_id = &data[offset..offset + 4];
        let chunk_size = u32::from_le_bytes([
            data[offset + 4],
            data[offset + 5],
            data[offset + 6],
            data[offset + 7],
        ]) as usize;
        let payload_start = offset + 8;
        let payload_end = payload_start.saturating_add(chunk_size).min(data.len());
        if chunk_id == b"fmt " && payload_end - payload_start >= 16 {
            let fmt = &data[payload_start..payload_end];
            format_tag = Some(u16::from_le_bytes([fmt[0], fmt[1]]));
            channels = Some(u16::from_le_bytes([fmt[2], fmt[3]]));
            sample_rate = Some(u32::from_le_bytes([fmt[4], fmt[5], fmt[6], fmt[7]]));
            bits_per_sample = Some(u16::from_le_bytes([fmt[14], fmt[15]]));
        } else if chunk_id == b"data" {
            pcm_data = Some(&data[payload_start..payload_end]);
        }
        let padded = chunk_size + (chunk_size % 2);
        offset = payload_start.saturating_add(padded);
    }

    let format_tag = format_tag.ok_or_else(|| format!("{}: missing fmt chunk", path.display()))?;
    let channels = channels.ok_or_else(|| format!("{}: missing channels", path.display()))?;
    let sample_rate =
        sample_rate.ok_or_else(|| format!("{}: missing sample rate", path.display()))?;
    let bits_per_sample =
        bits_per_sample.ok_or_else(|| format!("{}: missing bits_per_sample", path.display()))?;
    let pcm = pcm_data.ok_or_else(|| format!("{}: missing data chunk", path.display()))?;

    if channels == 0 || sample_rate == 0 {
        return Err(format!(
            "{}: invalid channels ({channels}) or sample rate ({sample_rate})",
            path.display()
        ));
    }

    struct WinAcc {
        start_sample: usize,
        end_sample: usize,
        sum_sq: f64,
        peak: f64,
        count: usize,
    }
    let ch_usize = channels as usize;
    let sr_f = sample_rate as f64;
    let mut win_accs: Vec<WinAcc> = windows
        .iter()
        .map(|w| WinAcc {
            start_sample: ((w.start_seconds * sr_f).floor().max(0.0) as usize) * ch_usize,
            end_sample: ((w.end_seconds * sr_f).ceil().max(0.0) as usize) * ch_usize,
            sum_sq: 0.0,
            peak: 0.0,
            count: 0,
        })
        .collect();

    let mut sum_sq = 0.0f64;
    let mut peak = 0.0f64;
    let mut clipped_samples = 0usize;
    let mut non_finite_samples = 0usize;
    let mut sample_count = 0usize;

    let mut record_sample = |s: f64| {
        if !s.is_finite() {
            non_finite_samples += 1;
            sample_count += 1;
            return;
        }
        let abs = s.abs();
        sum_sq += s * s;
        peak = peak.max(abs);
        if abs >= DEFAULT_CLIP_THRESHOLD {
            clipped_samples += 1;
        }
        for acc in &mut win_accs {
            if sample_count >= acc.start_sample && sample_count < acc.end_sample {
                acc.sum_sq += s * s;
                acc.peak = acc.peak.max(abs);
                acc.count += 1;
            }
        }
        sample_count += 1;
    };

    match (format_tag, bits_per_sample) {
        (1, 16) => {
            for &frame in pcm.as_chunks::<2>().0 {
                let s = i16::from_le_bytes(frame) as f64 / 32768.0;
                record_sample(s);
            }
        }
        (1, 24) => {
            for &frame in pcm.as_chunks::<3>().0 {
                let raw =
                    ((frame[0] as i32) | ((frame[1] as i32) << 8) | ((frame[2] as i32) << 16)) << 8
                        >> 8;
                let s = raw as f64 / 8_388_608.0;
                record_sample(s);
            }
        }
        (3, 32) => {
            for &frame in pcm.as_chunks::<4>().0 {
                let s = f32::from_le_bytes(frame) as f64;
                record_sample(s);
            }
        }
        _ => {
            return Err(format!(
                "{}: unsupported WAV format (tag={format_tag}, bits={bits_per_sample}); expected 16/24-bit PCM or 32-bit float",
                path.display()
            ));
        }
    }

    if non_finite_samples > 0 {
        return Err(format!(
            "{}: WAV contains {non_finite_samples} non-finite (NaN/Inf) sample(s)",
            path.display()
        ));
    }

    let total_frames = sample_count / ch_usize;
    let duration_seconds = total_frames as f64 / sr_f;
    let rms = if sample_count > 0 {
        (sum_sq / sample_count as f64).sqrt()
    } else {
        0.0
    };

    let win_out = win_accs
        .into_iter()
        .map(|a| WindowWavMetrics {
            rms: if a.count > 0 {
                (a.sum_sq / a.count as f64).sqrt()
            } else {
                0.0
            },
            peak: a.peak,
            sample_count: a.count,
        })
        .collect();

    Ok((
        WavMetrics {
            channels,
            sample_rate,
            bits_per_sample,
            duration_seconds,
            rms,
            peak,
            clipped_samples,
            non_finite_samples,
        },
        win_out,
    ))
}

fn print_recording_report(report: &RecordingReport) {
    println!("Recording log: {}", report.log_path.display());
    println!(
        "  Spoken lines: {}, sound cues: {}, total events: {} (speech channels: main={}, event={}, commentary={}; interrupts={}, queued={}, silenced={})",
        report.log.spoken_lines,
        report.log.sound_cues,
        report.log.total_events,
        report.log.speech_main,
        report.log.speech_event,
        report.log.speech_commentary,
        report.log.speech_interrupts,
        report.log.speech_queued,
        report.log.speech_silenced
    );
    if let (Some(wav_path), Some(wav)) = (&report.wav_path, &report.wav) {
        let rms_db = if wav.rms > 0.0 {
            20.0 * wav.rms.log10()
        } else {
            f64::NEG_INFINITY
        };
        let peak_db = if wav.peak > 0.0 {
            20.0 * wav.peak.log10()
        } else {
            f64::NEG_INFINITY
        };
        println!("Audio WAV: {}", wav_path.display());
        println!(
            "  {} ch, {} Hz, {}-bit, {:.2}s, RMS {:.1} dBFS, peak {:.1} dBFS, clipped samples: {}",
            wav.channels,
            wav.sample_rate,
            wav.bits_per_sample,
            wav.duration_seconds,
            rms_db,
            peak_db,
            wav.clipped_samples
        );
        println!(
            "  Note: WAV metrics only confirm non-silent, non-clipping stereo capture; review the WAV file by ear before shipping audio changes."
        );
    }
}

// ---------------------------------------------------------------------------
// macOS VoiceOver smoke check
// ---------------------------------------------------------------------------

pub fn check_voiceover_status() -> Result<String, String> {
    if !cfg!(target_os = "macos") {
        return Ok("VoiceOver check skipped (macOS only).".to_string());
    }
    let output = Command::new("pgrep")
        .args(["-x", "VoiceOver"])
        .output()
        .map_err(|e| format!("Could not check VoiceOver process: {e}"))?;
    if output.status.success() {
        Ok("VoiceOver is running on macOS; announcements use NSAccessibilityAnnouncementRequestedNotification.".to_string())
    } else {
        Ok("VoiceOver is not currently running on macOS (start VoiceOver to verify live announcements).".to_string())
    }
}

// ---------------------------------------------------------------------------
// Smoke runner over `--agent-server` JSON-RPC 2.0 stdio
// ---------------------------------------------------------------------------

const AGENT_INIT_TIMEOUT: Duration = Duration::from_secs(60);
const AGENT_CALL_TIMEOUT: Duration = Duration::from_secs(330);

struct AgentClient {
    child: Child,
    stdin: ChildStdin,
    lines: Receiver<Result<Option<String>, String>>,
    next_id: u64,
}

impl AgentClient {
    fn spawn(binary: &Path, cwd: &Path, env: &BTreeMap<String, String>) -> Result<Self, String> {
        let mut cmd = Command::new(binary);
        cmd.arg("--agent-server")
            .current_dir(cwd)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit());
        for (k, v) in env {
            cmd.env(k, v);
        }
        let mut child = cmd
            .spawn()
            .map_err(|e| format!("Could not start {}: {e}", binary.display()))?;
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| "Could not open stdin to agent server".to_string())?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| "Could not open stdout from agent server".to_string())?;
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let mut reader = BufReader::new(stdout);
            loop {
                let mut line = String::new();
                match reader.read_line(&mut line) {
                    Ok(0) => {
                        let _ = tx.send(Ok(None));
                        break;
                    }
                    Ok(_) => {
                        if tx.send(Ok(Some(line))).is_err() {
                            break;
                        }
                    }
                    Err(e) => {
                        let _ = tx.send(Err(e.to_string()));
                        break;
                    }
                }
            }
        });
        let mut client = Self {
            child,
            stdin,
            lines: rx,
            next_id: 1,
        };
        if let Err(err) = client.initialize() {
            client.kill();
            return Err(err);
        }
        Ok(client)
    }

    fn kill(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }

    fn initialize(&mut self) -> Result<(), String> {
        let _ = self.request(
            "initialize",
            json!({
                "protocolVersion": "2024-11-05",
                "capabilities": {},
                "clientInfo": { "name": "hearken-qa", "version": env!("CARGO_PKG_VERSION") }
            }),
            AGENT_INIT_TIMEOUT,
        )?;
        self.notify("notifications/initialized", json!({}))
    }

    fn notify(&mut self, method: &str, params: Value) -> Result<(), String> {
        let msg = json!({
            "jsonrpc": "2.0",
            "method": method,
            "params": params,
        });
        writeln!(self.stdin, "{msg}")
            .and_then(|()| self.stdin.flush())
            .map_err(|e| format!("Could not send `{method}` to agent server: {e}"))
    }

    fn request(&mut self, method: &str, params: Value, timeout: Duration) -> Result<Value, String> {
        let id = self.next_id;
        self.next_id += 1;
        let msg = json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params,
        });
        writeln!(self.stdin, "{msg}")
            .and_then(|()| self.stdin.flush())
            .map_err(|e| format!("Could not send `{method}` to agent server: {e}"))?;
        let deadline = std::time::Instant::now() + timeout;
        loop {
            let remaining = deadline.saturating_duration_since(std::time::Instant::now());
            let line = match self.lines.recv_timeout(remaining) {
                Ok(Ok(Some(line))) => line,
                Ok(Ok(None)) => {
                    return Err(format!(
                        "Agent server closed stdout while waiting for `{method}`"
                    ));
                }
                Ok(Err(e)) => {
                    return Err(format!("Could not read reply for `{method}`: {e}"));
                }
                Err(_) => {
                    self.kill();
                    return Err(format!(
                        "Agent server timed out after {}s waiting for `{method}` (is the binary built with agent-server?)",
                        timeout.as_secs()
                    ));
                }
            };
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            let val: Value = serde_json::from_str(trimmed)
                .map_err(|e| format!("Invalid JSON-RPC reply from agent server: {e}"))?;
            if val.get("id").and_then(Value::as_u64) != Some(id) {
                continue;
            }
            if let Some(err) = val.get("error") {
                return Err(format!("Agent server error for `{method}`: {err}"));
            }
            return Ok(val.get("result").cloned().unwrap_or(Value::Null));
        }
    }

    fn call_tool(&mut self, name: &str, arguments: Value) -> Result<String, String> {
        let result = self.request(
            "tools/call",
            json!({
                "name": name,
                "arguments": arguments,
            }),
            AGENT_CALL_TIMEOUT,
        )?;
        let is_error = result
            .get("isError")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let text = result
            .get("content")
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(|item| item.get("text").and_then(Value::as_str))
                    .collect::<Vec<_>>()
                    .join("\n")
            })
            .unwrap_or_default();
        if is_error {
            return Err(format!("Tool `{name}` returned error: {text}"));
        }
        Ok(text)
    }

    fn finish(mut self) {
        let _ = self.child.wait();
    }
}

pub fn run_smoke(opts: &SmokeOptions) -> Result<(), String> {
    let config_path = opts
        .config
        .clone()
        .unwrap_or_else(|| opts.folder.join(DEFAULT_CONFIG_FILE));
    let cfg = if config_path.is_file() {
        load_smoke_config(&config_path)?
    } else if opts.config.is_some() {
        return Err(format!("Smoke config not found: {}", config_path.display()));
    } else {
        SmokeConfig::default()
    };

    if opts.check_screen_names || cfg.screen_names.is_some() {
        let sn_cfg = cfg.screen_names.clone().unwrap_or(ScreenNamesConfig {
            trees: vec!["src".to_string(), "crates".to_string(), "games".to_string()],
            prefix_trees: Vec::new(),
            shared_names: Vec::new(),
        });
        run_screen_names(&ScreenNamesOptions {
            folder: opts.folder.clone(),
            trees: sn_cfg.trees,
            prefix_trees: sn_cfg.prefix_trees,
            shared_names: sn_cfg.shared_names,
            list: false,
        })?;
    }

    if opts.check_voiceover || cfg.check_voiceover {
        println!("{}", check_voiceover_status()?);
    }

    let folder = absolutize_path(&opts.folder)?;
    let binary = absolutize_path(&resolve_binary(opts, &cfg, &folder)?)?;
    let out_dir_raw = opts
        .out_dir
        .clone()
        .unwrap_or_else(|| folder.join("target").join("hearken-qa"));
    let out_dir = absolutize_path(&out_dir_raw)?;
    fs::create_dir_all(&out_dir)
        .map_err(|e| format!("Could not create {}: {e}", out_dir.display()))?;
    let recording_base = out_dir.join("smoke");

    run_smoke_against_binary(&binary, &folder, &cfg, &recording_base, opts.no_audio)
}

fn absolutize_path(path: &Path) -> Result<PathBuf, String> {
    if let Ok(canon) = fs::canonicalize(path) {
        return Ok(canon);
    }
    if path.is_absolute() {
        Ok(path.to_path_buf())
    } else {
        std::env::current_dir()
            .map(|cwd| cwd.join(path))
            .map_err(|e| format!("Could not resolve path {}: {e}", path.display()))
    }
}

fn resolve_binary(
    opts: &SmokeOptions,
    cfg: &SmokeConfig,
    folder: &Path,
) -> Result<PathBuf, String> {
    if let Some(bin) = &opts.binary {
        return Ok(bin.clone());
    }
    if let Some(bin) = &cfg.binary {
        let p = PathBuf::from(bin);
        return Ok(if p.is_absolute() { p } else { folder.join(p) });
    }
    let cargo_args = cfg
        .cargo_args
        .clone()
        .unwrap_or_else(|| default_cargo_args(folder));
    let status = Command::new("cargo")
        .args(&cargo_args)
        .current_dir(folder)
        .status()
        .map_err(|e| format!("Could not run cargo build for agent-server: {e}"))?;
    if !status.success() {
        return Err("cargo build for agent-server failed".to_string());
    }
    find_built_binary(folder)
}

fn default_cargo_args(folder: &Path) -> Vec<String> {
    let cargo_toml = folder.join("Cargo.toml");
    let has_feature = fs::read_to_string(&cargo_toml)
        .ok()
        .is_some_and(|text| has_agent_server_feature(&text));
    if has_feature {
        vec![
            "build".to_string(),
            "--features".to_string(),
            "agent-server".to_string(),
        ]
    } else {
        vec!["build".to_string()]
    }
}

fn has_agent_server_feature(cargo_toml: &str) -> bool {
    let mut in_features = false;
    for line in cargo_toml.lines() {
        let code = line.split('#').next().unwrap_or("").trim();
        if code.starts_with('[') {
            in_features = code == "[features]";
            continue;
        }
        if in_features {
            if let Some((key, _)) = code.split_once('=') {
                let key = key.trim().trim_matches('"').trim_matches('\'');
                if key == "agent-server" {
                    return true;
                }
            }
        }
    }
    false
}

fn find_built_binary(folder: &Path) -> Result<PathBuf, String> {
    let cargo_toml = folder.join("Cargo.toml");
    let text = fs::read_to_string(&cargo_toml)
        .map_err(|e| format!("Could not read {}: {e}", cargo_toml.display()))?;
    let bin_name =
        parse_package_name(&text).map(|pkg| format!("{pkg}{}", std::env::consts::EXE_SUFFIX));
    if let Some(bin_name) = bin_name {
        if let Ok(target_dir) = std::env::var("CARGO_TARGET_DIR") {
            let target_path = PathBuf::from(target_dir);
            let resolved = if target_path.is_absolute() {
                target_path
            } else {
                folder.join(target_path)
            };
            let candidate = resolved.join("debug").join(&bin_name);
            if candidate.is_file() {
                return Ok(candidate);
            }
        }
        for dir in folder.ancestors() {
            let candidate = dir.join("target").join("debug").join(&bin_name);
            if candidate.is_file() {
                return Ok(candidate);
            }
        }
    }
    Err(format!(
        "Could not locate built game binary for {}; pass --binary=PATH or set `binary` in {DEFAULT_CONFIG_FILE}.",
        folder.display()
    ))
}

fn parse_package_name(cargo_toml: &str) -> Option<String> {
    let mut in_pkg = false;
    for line in cargo_toml.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') {
            in_pkg = trimmed == "[package]";
            continue;
        }
        if in_pkg {
            if let Some(rest) = trimmed.strip_prefix("name") {
                if let Some((_, val)) = rest.split_once('=') {
                    let lits = extract_string_literals(val);
                    if let Some(name) = lits.into_iter().next() {
                        return Some(name);
                    }
                }
            }
        }
    }
    None
}

fn extract_screen_name(screen_reply: &str) -> Option<String> {
    for line in screen_reply.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix("screen:") {
            let name = rest
                .trim()
                .split(|c: char| c.is_whitespace() || c == '(')
                .next()
                .unwrap_or("")
                .trim();
            if !name.is_empty() {
                return Some(name.to_string());
            }
        }
    }
    let first = screen_reply
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())?;
    let token = first
        .split(|c: char| c.is_whitespace() || c == '(')
        .next()
        .unwrap_or("")
        .trim();
    if token.is_empty() {
        None
    } else {
        Some(token.to_string())
    }
}

pub fn run_smoke_against_binary(
    binary: &Path,
    cwd: &Path,
    cfg: &SmokeConfig,
    recording_base: &Path,
    cli_no_audio: bool,
) -> Result<(), String> {
    let mut client = AgentClient::spawn(binary, cwd, &cfg.env)?;
    let _ = client.call_tool(
        "record_start",
        json!({ "path": recording_base.display().to_string() }),
    )?;

    let mut last_spoken: Vec<String> = Vec::new();
    let mut pending_speech: Vec<String> = Vec::new();
    let mut visited_screens = BTreeSet::new();
    let mut spoken_by_screen: BTreeMap<String, usize> = BTreeMap::new();
    let mut current_screen: Option<String> = None;
    let mut quit_called = false;
    let mut silence_checked_key: Option<String> = None;

    for (idx, step) in cfg.steps.iter().enumerate() {
        match step {
            SmokeStep::Wait { seconds } => {
                flush_pending_speech(&current_screen, &mut pending_speech, &mut spoken_by_screen);
                let reply = client.call_tool("wait", json!({ "seconds": seconds }))?;
                let spoken = extract_spoken_lines(&reply);
                last_spoken = spoken.clone();
                pending_speech = spoken;
            }
            SmokeStep::WaitFor { text, seconds } => {
                flush_pending_speech(&current_screen, &mut pending_speech, &mut spoken_by_screen);
                let mut args = json!({ "text": text });
                if let Some(s) = seconds {
                    args["seconds"] = json!(s);
                }
                let reply = client.call_tool("wait_for", args)?;
                if is_not_heard_reply(&reply) {
                    return Err(format!(
                        "steps[{idx}]: wait_for `{text}` timed out without hearing it: {}",
                        reply.trim()
                    ));
                }
                let spoken = extract_spoken_lines(&reply);
                last_spoken = spoken.clone();
                pending_speech = spoken;
            }
            SmokeStep::Press { key, times, settle } => {
                flush_pending_speech(&current_screen, &mut pending_speech, &mut spoken_by_screen);
                let mut args = json!({ "key": key });
                if let Some(t) = times {
                    args["times"] = json!(t);
                }
                if let Some(s) = settle {
                    args["settle"] = json!(s);
                }
                let reply = client.call_tool("press", args)?;
                let spoken = extract_spoken_lines(&reply);
                last_spoken = spoken.clone();
                pending_speech = spoken;
            }
            SmokeStep::Pad {
                button,
                how,
                times,
                settle,
            } => {
                flush_pending_speech(&current_screen, &mut pending_speech, &mut spoken_by_screen);
                let mut args = json!({ "button": button });
                if let Some(h) = how {
                    args["how"] = json!(h);
                }
                if let Some(t) = times {
                    args["times"] = json!(t);
                }
                if let Some(s) = settle {
                    args["settle"] = json!(s);
                }
                let reply = client.call_tool("pad", args)?;
                let spoken = extract_spoken_lines(&reply);
                last_spoken = spoken.clone();
                pending_speech = spoken;
            }
            SmokeStep::Gesture { gesture, lift } => {
                flush_pending_speech(&current_screen, &mut pending_speech, &mut spoken_by_screen);
                let mut args = json!({ "gesture": gesture });
                if let Some(l) = lift {
                    args["lift"] = json!(l);
                }
                let reply = client.call_tool("gesture", args)?;
                let spoken = extract_spoken_lines(&reply);
                last_spoken = spoken.clone();
                pending_speech = spoken;
            }
            SmokeStep::Lockstep { on } => {
                let _ = client.call_tool("lockstep", json!({ "on": on }))?;
            }
            SmokeStep::Screen => {
                let reply = client.call_tool("screen", json!({}))?;
                if let Some(name) = extract_screen_name(&reply) {
                    visited_screens.insert(name.clone());
                    let entry = spoken_by_screen.entry(name.clone()).or_insert(0);
                    *entry += pending_speech.len();
                    pending_speech.clear();
                    current_screen = Some(name);
                }
            }
            SmokeStep::Listen => {
                flush_pending_speech(&current_screen, &mut pending_speech, &mut spoken_by_screen);
                let reply = client.call_tool("listen", json!({}))?;
                let spoken = extract_spoken_lines(&reply);
                last_spoken = spoken.clone();
                pending_speech = spoken;
            }
            SmokeStep::AssertScreen {
                equals,
                prefix,
                non_empty,
            } => {
                let reply = client.call_tool("screen", json!({}))?;
                let name = extract_screen_name(&reply).unwrap_or_default();
                if *non_empty && name.is_empty() {
                    return Err(format!("steps[{idx}]: expected a non-empty screen name"));
                }
                if let Some(eq) = equals {
                    if &name != eq {
                        return Err(format!(
                            "steps[{idx}]: expected screen `{eq}`, got `{name}`"
                        ));
                    }
                }
                if let Some(pref) = prefix {
                    if !name.starts_with(pref) {
                        return Err(format!(
                            "steps[{idx}]: expected screen starting with `{pref}`, got `{name}`"
                        ));
                    }
                }
                if !name.is_empty() {
                    visited_screens.insert(name.clone());
                    let entry = spoken_by_screen.entry(name.clone()).or_insert(0);
                    *entry += pending_speech.len();
                    pending_speech.clear();
                    current_screen = Some(name);
                }
            }
            SmokeStep::AssertSpoken {
                contains,
                non_empty,
            } => {
                if last_spoken.is_empty() {
                    let reply = client.call_tool("listen", json!({}))?;
                    let spoken = extract_spoken_lines(&reply);
                    last_spoken = spoken.clone();
                    if let Some(screen) = &current_screen {
                        *spoken_by_screen.entry(screen.clone()).or_insert(0) += spoken.len();
                    } else {
                        pending_speech.extend(spoken);
                    }
                }
                let joined = last_spoken.join("\n");
                if *non_empty && last_spoken.is_empty() {
                    return Err(format!(
                        "steps[{idx}]: expected spoken feedback, but nothing was spoken"
                    ));
                }
                if let Some(needle) = contains {
                    if !needle.is_empty() && !joined.to_lowercase().contains(&needle.to_lowercase())
                    {
                        return Err(format!(
                            "steps[{idx}]: expected spoken text containing `{needle}`, got `{joined}`"
                        ));
                    }
                }
            }
            SmokeStep::AssertSilenced { key, settle } => {
                flush_pending_speech(&current_screen, &mut pending_speech, &mut spoken_by_screen);
                let chosen = key.clone().unwrap_or_else(|| cfg.silence_key.clone());
                let mut args = json!({ "key": chosen });
                args["settle"] = json!(settle.unwrap_or(0.2));
                let _ = client.call_tool("press", args)?;
                silence_checked_key = Some(chosen);
            }
            SmokeStep::Quit => {
                flush_pending_speech(&current_screen, &mut pending_speech, &mut spoken_by_screen);
                if cfg.check_silence_key && silence_checked_key.is_none() {
                    let chosen = cfg.silence_key.clone();
                    let _ = client.call_tool("press", json!({ "key": chosen, "settle": 0.2 }))?;
                    silence_checked_key = Some(chosen);
                }
                let _ = client.call_tool("record_stop", json!({}))?;
                let _ = client.call_tool("quit_game", json!({}))?;
                quit_called = true;
                break;
            }
        }
    }

    flush_pending_speech(&current_screen, &mut pending_speech, &mut spoken_by_screen);

    if !quit_called {
        if cfg.check_silence_key && silence_checked_key.is_none() {
            let chosen = cfg.silence_key.clone();
            let _ = client.call_tool("press", json!({ "key": chosen, "settle": 0.2 }))?;
            silence_checked_key = Some(chosen);
        }
        let _ = client.call_tool("record_stop", json!({}))?;
        let _ = client.call_tool("quit_game", json!({}))?;
    }
    client.finish();

    if cfg.require_spoken_per_screen {
        for screen in &visited_screens {
            if spoken_by_screen.get(screen).copied().unwrap_or(0) == 0 {
                return Err(format!(
                    "Visited screen `{screen}` produced no spoken feedback during smoke run"
                ));
            }
        }
    }

    let report = verify_recording(&VerifyRecordingOptions {
        target: recording_base.to_path_buf(),
        min_rms: cfg.min_rms,
        min_seconds: cfg.min_seconds,
        min_spoken: cfg.min_spoken,
        min_channels: cfg.min_channels,
        max_peak: cfg.max_peak,
        max_clipped_samples: cfg.max_clipped_samples,
        windows: cfg.windows.clone(),
        require_silenced: cfg.check_silence_key || silence_checked_key.is_some(),
        silence_key: silence_checked_key,
        no_audio: cli_no_audio || !cfg.require_audio,
    })?;
    println!(
        "Smoke run passed ({} screen(s) visited: {}).",
        visited_screens.len(),
        visited_screens.into_iter().collect::<Vec<_>>().join(", ")
    );
    print_recording_report(&report);
    Ok(())
}

fn flush_pending_speech(
    current_screen: &Option<String>,
    pending_speech: &mut Vec<String>,
    spoken_by_screen: &mut BTreeMap<String, usize>,
) {
    if pending_speech.is_empty() {
        return;
    }
    if let Some(screen) = current_screen {
        *spoken_by_screen.entry(screen.clone()).or_insert(0) += pending_speech.len();
    }
    pending_speech.clear();
}

fn is_not_heard_reply(reply: &str) -> bool {
    reply
        .lines()
        .any(|line| line.trim().starts_with("(not heard:"))
}

fn extract_spoken_lines(reply: &str) -> Vec<String> {
    let mut spoken = Vec::new();
    for line in reply.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty()
            || trimmed == "(silence)"
            || trimmed.starts_with("(not heard:")
            || trimmed.starts_with("[sound")
            || trimmed.starts_with("sound:")
            || trimmed.starts_with("(sound:")
        {
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix("said:") {
            let text = rest.trim();
            if !text.is_empty() {
                spoken.push(text.to_string());
            }
        } else {
            spoken.push(trimmed.to_string());
        }
    }
    spoken
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs::File;

    fn write_test_wav(path: &Path, channels: u16, sample_rate: u32, samples: &[i16]) {
        let data_bytes = (samples.len() * 2) as u32;
        let riff_size = 36 + data_bytes;
        let byte_rate = sample_rate * channels as u32 * 2;
        let block_align = channels * 2;
        let mut f = File::create(path).unwrap();
        f.write_all(b"RIFF").unwrap();
        f.write_all(&riff_size.to_le_bytes()).unwrap();
        f.write_all(b"WAVE").unwrap();
        f.write_all(b"fmt ").unwrap();
        f.write_all(&16u32.to_le_bytes()).unwrap();
        f.write_all(&1u16.to_le_bytes()).unwrap();
        f.write_all(&channels.to_le_bytes()).unwrap();
        f.write_all(&sample_rate.to_le_bytes()).unwrap();
        f.write_all(&byte_rate.to_le_bytes()).unwrap();
        f.write_all(&block_align.to_le_bytes()).unwrap();
        f.write_all(&16u16.to_le_bytes()).unwrap();
        f.write_all(b"data").unwrap();
        f.write_all(&data_bytes.to_le_bytes()).unwrap();
        for s in samples {
            f.write_all(&s.to_le_bytes()).unwrap();
        }
    }

    #[test]
    fn parse_smoke_config_parses_generic_json() {
        let raw = r#"{
            "require_audio": true,
            "min_rms": 0.001,
            "min_seconds": 0.5,
            "screen_names": {
                "trees": ["src", "games"],
                "prefix_trees": ["games"],
                "shared_names": ["results", "pages"]
            },
            "steps": [
                { "action": "wait", "seconds": 0.3 },
                { "action": "assert_screen", "equals": "title" },
                { "action": "assert_spoken", "contains": "Main menu" },
                { "action": "press", "key": "down", "settle": 0.2 },
                { "action": "gesture", "gesture": "flick_right" },
                { "action": "quit" }
            ]
        }"#;
        let cfg = parse_smoke_config_str(raw).unwrap();
        assert_eq!(cfg.min_rms, 0.001);
        assert_eq!(cfg.steps.len(), 6);
        let sn = cfg.screen_names.unwrap();
        assert_eq!(sn.prefix_trees, vec!["games"]);
        assert_eq!(sn.shared_names, vec!["results", "pages"]);
    }

    #[test]
    fn screen_names_detects_duplicates_empty_and_prefix_rules() {
        let tmp = tempfile::tempdir().unwrap();
        let src = tmp.path().join("src");
        let game = tmp.path().join("games").join("harbor-bell").join("src");
        fs::create_dir_all(&src).unwrap();
        fs::create_dir_all(&game).unwrap();

        fs::write(
            src.join("menu.rs"),
            r#"
            const TITLE: &str = "title_menu";
            impl State for TitleMenu {
                fn name(&self) -> &'static str { TITLE }
            }
            impl State for SharedResults {
                fn name(&self) -> &'static str { "results" }
            }
            #[cfg(test)]
            mod tests {
                impl State for DupInTest {
                    fn name(&self) -> &'static str { "title_menu" }
                }
            }
            "#,
        )
        .unwrap();
        fs::write(
            game.join("play.rs"),
            r#"
            impl State for PlayScreen {
                fn name(&self) -> &'static str { "harbor_bell_play" }
            }
            impl State for ResultsScreen {
                fn name(&self) -> &'static str { "results" }
            }
            "#,
        )
        .unwrap();

        let report = check_screen_names(&ScreenNamesOptions {
            folder: tmp.path().to_path_buf(),
            trees: vec!["src".into(), "games".into()],
            prefix_trees: vec!["games".into()],
            shared_names: vec!["results".into()],
            list: false,
        })
        .unwrap();
        assert!(
            report.errors.is_empty(),
            "unexpected errors: {:?}",
            report.errors
        );
        assert_eq!(report.screens.len(), 4);

        // Adding a duplicate and an unprefixed game screen should fail.
        fs::write(
            game.join("bad.rs"),
            r#"
            impl State for BadScreen {
                fn name(&self) -> &'static str { "wrong_prefix" }
            }
            impl State for DupScreen {
                fn name(&self) -> &'static str { "harbor_bell_play" }
            }
            "#,
        )
        .unwrap();
        let bad = check_screen_names(&ScreenNamesOptions {
            folder: tmp.path().to_path_buf(),
            trees: vec!["src".into(), "games".into()],
            prefix_trees: vec!["games".into()],
            shared_names: vec!["results".into()],
            list: false,
        })
        .unwrap();
        assert_eq!(bad.errors.len(), 2, "errors: {:?}", bad.errors);
    }

    #[test]
    fn verify_recording_validates_stereo_non_silent_wav_and_log() {
        let tmp = tempfile::tempdir().unwrap();
        let base = tmp.path().join("smoke");
        let wav = base.with_extension("wav");
        let log = base.with_extension("log");

        // 0.5s stereo sine tone at 44100 Hz
        let sr = 44100u32;
        let frames = (sr / 2) as usize;
        let mut samples = Vec::with_capacity(frames * 2);
        for i in 0..frames {
            let v = ((i as f64 * 440.0 * std::f64::consts::TAU / sr as f64).sin() * 8000.0) as i16;
            samples.push(v);
            samples.push(v);
        }
        write_test_wav(&wav, 2, sr, &samples);
        fs::write(
            &log,
            "# Test playtest\n[    0.050] said: Main menu\n[    0.200] sound: click\n",
        )
        .unwrap();

        let report = verify_recording(&VerifyRecordingOptions {
            target: base.clone(),
            min_rms: DEFAULT_MIN_RMS,
            min_seconds: DEFAULT_MIN_SECONDS,
            min_spoken: 1,
            min_channels: 2,
            max_peak: Some(DEFAULT_MAX_PEAK),
            max_clipped_samples: Some(DEFAULT_MAX_CLIPPED_SAMPLES),
            windows: Vec::new(),
            require_silenced: false,
            silence_key: None,
            no_audio: false,
        })
        .unwrap();
        assert_eq!(report.log.spoken_lines, 1);
        assert_eq!(report.log.sound_cues, 1);
        assert!(report.wav.unwrap().rms > 0.1);

        // Silent WAV must fail.
        let silent = vec![0i16; frames * 2];
        write_test_wav(&wav, 2, sr, &silent);
        let err = verify_recording(&VerifyRecordingOptions {
            target: base,
            min_rms: DEFAULT_MIN_RMS,
            min_seconds: DEFAULT_MIN_SECONDS,
            min_spoken: 1,
            min_channels: 2,
            max_peak: Some(DEFAULT_MAX_PEAK),
            max_clipped_samples: Some(DEFAULT_MAX_CLIPPED_SAMPLES),
            windows: Vec::new(),
            require_silenced: false,
            silence_key: None,
            no_audio: false,
        })
        .unwrap_err();
        assert!(err.contains("silent"), "unexpected err: {err}");
    }

    fn write_test_wav_f32(path: &Path, channels: u16, sample_rate: u32, samples: &[f32]) {
        let data_bytes = (samples.len() * 4) as u32;
        let riff_size = 36 + data_bytes;
        let byte_rate = sample_rate * channels as u32 * 4;
        let block_align = channels * 4;
        let mut f = File::create(path).unwrap();
        f.write_all(b"RIFF").unwrap();
        f.write_all(&riff_size.to_le_bytes()).unwrap();
        f.write_all(b"WAVE").unwrap();
        f.write_all(b"fmt ").unwrap();
        f.write_all(&16u32.to_le_bytes()).unwrap();
        f.write_all(&3u16.to_le_bytes()).unwrap();
        f.write_all(&channels.to_le_bytes()).unwrap();
        f.write_all(&sample_rate.to_le_bytes()).unwrap();
        f.write_all(&byte_rate.to_le_bytes()).unwrap();
        f.write_all(&block_align.to_le_bytes()).unwrap();
        f.write_all(&32u16.to_le_bytes()).unwrap();
        f.write_all(b"data").unwrap();
        f.write_all(&data_bytes.to_le_bytes()).unwrap();
        for s in samples {
            f.write_all(&s.to_le_bytes()).unwrap();
        }
    }

    #[test]
    fn verify_recording_detects_clipping_and_non_finite_samples() {
        let tmp = tempfile::tempdir().unwrap();
        let base = tmp.path().join("clip");
        let wav = base.with_extension("wav");
        let log = base.with_extension("log");
        fs::write(&log, "[    0.050] said: Hello\n").unwrap();

        let sr = 8000u32;
        let clipped = vec![i16::MAX; sr as usize];
        write_test_wav(&wav, 2, sr, &clipped);
        let err = verify_recording(&VerifyRecordingOptions {
            target: base.clone(),
            min_rms: DEFAULT_MIN_RMS,
            min_seconds: DEFAULT_MIN_SECONDS,
            min_spoken: 1,
            min_channels: 2,
            max_peak: Some(DEFAULT_MAX_PEAK),
            max_clipped_samples: Some(8),
            windows: Vec::new(),
            require_silenced: false,
            silence_key: None,
            no_audio: false,
        })
        .unwrap_err();
        assert!(err.contains("clipped"), "unexpected err: {err}");

        let mut with_nan = vec![0.25f32; sr as usize];
        with_nan[100] = f32::NAN;
        write_test_wav_f32(&wav, 2, sr, &with_nan);
        let err = analyze_wav(&wav).unwrap_err();
        assert!(err.contains("non-finite"), "unexpected err: {err}");

        let mut with_inf = vec![0.25f32; sr as usize];
        with_inf[50] = f32::INFINITY;
        write_test_wav_f32(&wav, 2, sr, &with_inf);
        let err = analyze_wav(&wav).unwrap_err();
        assert!(err.contains("non-finite"), "unexpected err: {err}");
    }

    #[test]
    fn verify_recording_checks_windows_silence_key_and_speech_channels() {
        let tmp = tempfile::tempdir().unwrap();
        let base = tmp.path().join("win");
        let wav = base.with_extension("wav");
        let log = base.with_extension("log");

        let sr = 8000u32;
        let frames = sr as usize; // 1.0s
        let mut samples = vec![0i16; frames * 2];
        // Energy only in [0.5s, 1.0s]
        for i in (frames / 2)..frames {
            let v = ((i as f64 * 440.0 * std::f64::consts::TAU / sr as f64).sin() * 8000.0) as i16;
            samples[i * 2] = v;
            samples[i * 2 + 1] = v;
        }
        write_test_wav(&wav, 2, sr, &samples);
        fs::write(
            &log,
            "[    0.050] said: Title\n\
             [    0.050] speech: channel=main interrupt=true\n\
             [    0.400] said: [event] Beacon\n\
             [    0.400] speech: channel=event interrupt=false\n\
             [    0.600] sound: beacon\n\
             [    0.700] agent key down: f2\n\
             [    0.710] speech: silenced\n",
        )
        .unwrap();

        let report = verify_recording(&VerifyRecordingOptions {
            target: base.clone(),
            min_rms: DEFAULT_MIN_RMS,
            min_seconds: 0.5,
            min_spoken: 2,
            min_channels: 2,
            max_peak: Some(0.95),
            max_clipped_samples: Some(0),
            windows: vec![
                WindowAssertion {
                    label: Some("quiet-intro".into()),
                    start_seconds: 0.0,
                    end_seconds: 0.4,
                    min_rms: None,
                    max_rms: Some(0.01),
                    max_peak: Some(0.01),
                    min_sound_cues: None,
                    require_sound: None,
                },
                WindowAssertion {
                    label: Some("active-play".into()),
                    start_seconds: 0.5,
                    end_seconds: 1.0,
                    min_rms: Some(0.05),
                    max_rms: None,
                    max_peak: Some(0.95),
                    min_sound_cues: Some(1),
                    require_sound: Some("beacon".into()),
                },
            ],
            require_silenced: true,
            silence_key: Some("f2".into()),
            no_audio: false,
        })
        .unwrap();
        assert_eq!(report.log.speech_main, 1);
        assert_eq!(report.log.speech_event, 1);
        assert_eq!(report.log.speech_interrupts, 1);
        assert_eq!(report.log.speech_queued, 1);
        assert_eq!(report.log.speech_silenced, 1);

        // Requiring a sound cue that did not occur in [0.0, 0.4] must fail.
        let err = verify_recording(&VerifyRecordingOptions {
            target: base.clone(),
            min_rms: DEFAULT_MIN_RMS,
            min_seconds: 0.5,
            min_spoken: 1,
            min_channels: 2,
            max_peak: Some(0.95),
            max_clipped_samples: Some(0),
            windows: vec![WindowAssertion {
                label: Some("missing-cue".into()),
                start_seconds: 0.0,
                end_seconds: 0.4,
                min_rms: None,
                max_rms: None,
                max_peak: None,
                min_sound_cues: None,
                require_sound: Some("beacon".into()),
            }],
            require_silenced: false,
            silence_key: None,
            no_audio: false,
        })
        .unwrap_err();
        assert!(
            err.contains("missing required sound cue"),
            "unexpected err: {err}"
        );

        // A `speech: silenced` logged BEFORE the key press at the same timestamp must not pass.
        fs::write(
            &log,
            "[    0.050] said: Title\n\
             [    0.100] speech: silenced\n\
             [    0.100] agent key down: f2\n",
        )
        .unwrap();
        let err = verify_recording(&VerifyRecordingOptions {
            target: base.clone(),
            min_rms: DEFAULT_MIN_RMS,
            min_seconds: 0.5,
            min_spoken: 1,
            min_channels: 2,
            max_peak: Some(0.95),
            max_clipped_samples: Some(0),
            windows: Vec::new(),
            require_silenced: true,
            silence_key: Some("f2".into()),
            no_audio: false,
        })
        .unwrap_err();
        assert!(
            err.contains("did not trigger `speech: silenced`"),
            "unexpected err: {err}"
        );

        // An unrelated `speech: silenced` well after the key press must not pass.
        fs::write(
            &log,
            "[    0.050] said: Title\n\
             [    0.100] agent key down: f2\n\
             [    0.950] speech: silenced\n",
        )
        .unwrap();
        let err = verify_recording(&VerifyRecordingOptions {
            target: base,
            min_rms: DEFAULT_MIN_RMS,
            min_seconds: 0.5,
            min_spoken: 1,
            min_channels: 2,
            max_peak: Some(0.95),
            max_clipped_samples: Some(0),
            windows: Vec::new(),
            require_silenced: true,
            silence_key: Some("f2".into()),
            no_audio: false,
        })
        .unwrap_err();
        assert!(
            err.contains("did not trigger `speech: silenced`"),
            "unexpected err: {err}"
        );
    }

    #[test]
    fn parse_smoke_config_parses_clipping_windows_and_silence_key() {
        let raw = r#"{
            "max_peak": 0.98,
            "max_clipped_samples": 4,
            "silence_key": "f2",
            "windows": [
                {
                    "label": "practice",
                    "start_seconds": 0.2,
                    "end_seconds": 1.2,
                    "min_rms": 0.005,
                    "min_sound_cues": 1,
                    "require_sound": "voice"
                }
            ],
            "steps": [
                { "action": "assert_silenced" },
                { "action": "quit" }
            ]
        }"#;
        let cfg = parse_smoke_config_str(raw).unwrap();
        assert_eq!(cfg.max_peak, Some(0.98));
        assert_eq!(cfg.max_clipped_samples, Some(4));
        assert_eq!(cfg.silence_key, "f2");
        assert!(cfg.check_silence_key);
        assert_eq!(cfg.windows.len(), 1);
        assert_eq!(cfg.windows[0].require_sound.as_deref(), Some("voice"));
    }

    #[test]
    fn extract_screen_name_parses_agent_server_screen_reply() {
        assert_eq!(
            extract_screen_name("screen: title_menu\nstack: title_menu\n"),
            Some("title_menu".to_string())
        );
        assert_eq!(
            extract_screen_name("harbor_play (phase: sailing)\n"),
            Some("harbor_play".to_string())
        );
    }

    #[test]
    fn extract_spoken_lines_filters_silence_not_heard_and_sounds() {
        assert!(extract_spoken_lines("(silence)\n").is_empty());
        assert!(extract_spoken_lines("(not heard: Settings)\n").is_empty());
        assert!(is_not_heard_reply("(not heard: Settings)\n"));
        assert!(extract_spoken_lines("sound: click\n[sound] chime\n").is_empty());
        assert_eq!(
            extract_spoken_lines("(silence)\nsound: click\nsaid: Main menu\nPlay\n"),
            vec!["Main menu".to_string(), "Play".to_string()]
        );
    }

    #[test]
    fn has_agent_server_feature_detects_declared_feature() {
        assert!(has_agent_server_feature(
            "[package]\nname = \"demo\"\n[features]\nagent-server = [\"hearken/agent-server\"]\n"
        ));
        assert!(!has_agent_server_feature(
            "[package]\nname = \"demo\"\n[dependencies]\nhearken = \"0.1\"\n"
        ));
    }
}
