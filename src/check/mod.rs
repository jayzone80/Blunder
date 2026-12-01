//! Validation diagnostics, configurable thresholds, and text/JSON formatting.

pub mod tiers;
pub mod validate;

use std::collections::BTreeMap;

use crate::dsl::Span;
use crate::export::json::JsonValue;
use crate::ops::EvalError;
pub use tiers::{ALL_TIERS, FidelityTier, TierSpec};
pub use validate::{CheckConfig, check_asset};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Severity {
    Error,
    Warning,
}

impl Severity {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Error => "error",
            Self::Warning => "warning",
        }
    }
}

#[derive(Debug, Clone)]
pub struct Diagnostic {
    pub severity: Severity,
    pub code: String,
    pub slug: String,
    pub stage: String, // "cage" | "evaluated" | "eval"
    pub submesh: String,
    pub elements: Vec<String>,
    pub op_id: Option<String>,
    pub span: Option<Span>,
    pub message: String,
    pub hint: String,
}

impl Diagnostic {
    pub fn from_eval_error(e: &EvalError) -> Self {
        Self {
            severity: Severity::Error,
            code: e.code.clone(),
            slug: e.slug.clone(),
            stage: "eval".to_string(),
            submesh: e.submesh.clone(),
            elements: Vec::new(),
            op_id: e.op_id.clone(),
            span: Some(e.span.clone()),
            message: e.message.clone(),
            hint: e
                .hint
                .clone()
                .unwrap_or_else(|| "check the operation arguments and input selection".to_string()),
        }
    }

    pub fn format_text(&self) -> String {
        let mut out = format!(
            "{}[{}] {} ({}) in submesh `{}`\n",
            self.severity.as_str(),
            self.code,
            self.slug,
            self.stage,
            self.submesh
        );
        if let Some(ref sp) = self.span
            && !sp.file.is_empty()
        {
            if let Some(ref op) = self.op_id {
                out.push_str(&format!("  --> {sp} (operation `{op}`)\n"));
            } else {
                out.push_str(&format!("  --> {sp}\n"));
            }
        }
        if !self.elements.is_empty() {
            let preview: Vec<&str> = self.elements.iter().take(8).map(|s| s.as_str()).collect();
            let extra = if self.elements.len() > 8 {
                format!(" (+{} more)", self.elements.len() - 8)
            } else {
                String::new()
            };
            out.push_str(&format!("  = elements: {}{}\n", preview.join(", "), extra));
        }
        out.push_str(&format!("  = detail: {}\n", self.message));
        if !self.hint.is_empty() {
            out.push_str(&format!("  = hint: {}\n", self.hint));
        }
        out
    }

    pub fn to_json(&self) -> JsonValue {
        let mut m = BTreeMap::new();
        m.insert("severity".to_string(), self.severity.as_str().into());
        m.insert("code".to_string(), self.code.clone().into());
        m.insert("slug".to_string(), self.slug.clone().into());
        m.insert("stage".to_string(), self.stage.clone().into());
        m.insert("submesh".to_string(), self.submesh.clone().into());
        m.insert(
            "elements".to_string(),
            JsonValue::Array(self.elements.iter().cloned().map(JsonValue::from).collect()),
        );
        if let Some(ref op) = self.op_id {
            m.insert("op".to_string(), op.clone().into());
        }
        if let Some(ref sp) = self.span {
            let mut sm = BTreeMap::new();
            sm.insert("file".to_string(), sp.file.clone().into());
            sm.insert("line".to_string(), sp.line.into());
            sm.insert("col".to_string(), sp.col.into());
            m.insert("span".to_string(), sm.into());
        }
        m.insert("message".to_string(), self.message.clone().into());
        m.insert("hint".to_string(), self.hint.clone().into());
        m.into()
    }
}

#[derive(Debug, Clone)]
pub struct CheckReport {
    pub diagnostics: Vec<Diagnostic>,
}

impl CheckReport {
    pub fn error_count(&self) -> usize {
        self.diagnostics
            .iter()
            .filter(|d| d.severity == Severity::Error)
            .count()
    }

    pub fn warning_count(&self) -> usize {
        self.diagnostics
            .iter()
            .filter(|d| d.severity == Severity::Warning)
            .count()
    }

    pub fn has_errors(&self) -> bool {
        self.error_count() > 0
    }

    pub fn format_text(&self) -> String {
        let mut out = String::new();
        for d in &self.diagnostics {
            out.push_str(&d.format_text());
            out.push('\n');
        }
        out.push_str(&format!(
            "summary: {} error(s), {} warning(s)\n",
            self.error_count(),
            self.warning_count()
        ));
        out
    }

    pub fn to_json(&self) -> JsonValue {
        let mut m = BTreeMap::new();
        m.insert("errors".to_string(), self.error_count().into());
        m.insert("warnings".to_string(), self.warning_count().into());
        m.insert("ok".to_string(), (!self.has_errors()).into());
        m.insert(
            "diagnostics".to_string(),
            JsonValue::Array(self.diagnostics.iter().map(Diagnostic::to_json).collect()),
        );
        m.into()
    }
}
