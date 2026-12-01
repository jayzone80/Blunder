//! `blunder` — an LLM-first, zero-dependency 3D modeling toolchain in Rust.

pub mod check;
pub mod dsl;
pub mod export;
pub mod info;
pub mod math;
pub mod mesh;
pub mod ops;
pub mod pick;
pub mod render;

use std::path::Path;

use crate::check::{CheckConfig, CheckReport, Diagnostic, FidelityTier, check_asset};
use crate::dsl::parse_file;
use crate::ops::{EvaluatedAsset, evaluate_asset};

#[derive(Debug)]
pub enum LoadError {
    Io(String),
    Parse(dsl::ParseError),
    Eval(Vec<Diagnostic>),
}

/// Load, parse, and evaluate a `.blu` file from disk.
pub fn load_and_eval(path: &Path, until_op: Option<&str>) -> Result<EvaluatedAsset, LoadError> {
    let src = std::fs::read_to_string(path)
        .map_err(|e| LoadError::Io(format!("failed to read '{}': {e}", path.display())))?;
    let name = path.display().to_string();
    load_and_eval_str(&name, &src, until_op)
}

pub fn load_and_eval_str(
    file: &str,
    src: &str,
    until_op: Option<&str>,
) -> Result<EvaluatedAsset, LoadError> {
    let ast = parse_file(file, src).map_err(LoadError::Parse)?;
    evaluate_asset(&ast, until_op).map_err(|errs| {
        LoadError::Eval(errs.iter().map(Diagnostic::from_eval_error).collect())
    })
}

pub fn run_check_with_tier(
    asset: &EvaluatedAsset,
    tier_override: Option<FidelityTier>,
    mut cfg: CheckConfig,
) -> CheckReport {
    if let Some(t) = tier_override {
        cfg.tier = t;
    } else if let Some(ref ts) = asset.tier
        && let Ok(t) = FidelityTier::parse(ts)
    {
        cfg.tier = t;
    }
    check_asset(asset, &cfg)
}
