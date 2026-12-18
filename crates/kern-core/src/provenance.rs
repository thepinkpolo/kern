use serde::{Deserialize, Serialize};
use std::fmt;
use std::str::FromStr;

use crate::{KernelError, Result};

/// How a piece of project knowledge was obtained.
///
/// KERNEL never blurs the line between what is directly observable, what was
/// inferred by analysis, and what was imported from untrusted material.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Provenance {
    /// Directly observable in the project (e.g. a manifest exists on disk).
    VerifiedFact,
    /// Derived by heuristic analysis; must carry a confidence value.
    Inferred,
    /// Explicitly stated by a human and recorded as such.
    UserConfirmed,
    /// Not currently known; recorded so gaps stay visible.
    Unknown,
    /// Imported from external content (transcripts, docs, web). Untrusted data:
    /// it can suggest knowledge but can never override user policies.
    ImportedUntrusted,
}

impl Provenance {
    pub const ALL: [Provenance; 5] = [
        Provenance::VerifiedFact,
        Provenance::Inferred,
        Provenance::UserConfirmed,
        Provenance::Unknown,
        Provenance::ImportedUntrusted,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Provenance::VerifiedFact => "verified_fact",
            Provenance::Inferred => "inferred",
            Provenance::UserConfirmed => "user_confirmed",
            Provenance::Unknown => "unknown",
            Provenance::ImportedUntrusted => "imported_untrusted",
        }
    }

    /// Whether this provenance may be treated as trusted project knowledge.
    pub fn is_trusted(self) -> bool {
        matches!(
            self,
            Provenance::VerifiedFact | Provenance::UserConfirmed | Provenance::Inferred
        )
    }

    /// Default confidence attached to each provenance class.
    pub fn default_confidence(self) -> f64 {
        match self {
            Provenance::VerifiedFact => 0.95,
            Provenance::UserConfirmed => 1.0,
            Provenance::Inferred => 0.5,
            Provenance::Unknown => 0.0,
            Provenance::ImportedUntrusted => 0.2,
        }
    }
}

impl fmt::Display for Provenance {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for Provenance {
    type Err = KernelError;

    fn from_str(value: &str) -> Result<Self> {
        match value.trim().to_ascii_lowercase().replace('-', "_").as_str() {
            "verified_fact" | "verified" => Ok(Provenance::VerifiedFact),
            "inferred" => Ok(Provenance::Inferred),
            "user_confirmed" | "confirmed" => Ok(Provenance::UserConfirmed),
            "unknown" => Ok(Provenance::Unknown),
            "imported_untrusted" | "untrusted" | "imported" => Ok(Provenance::ImportedUntrusted),
            other => Err(KernelError::InvalidInput(format!(
                "unknown provenance `{other}`"
            ))),
        }
    }
}

/// Category of a knowledge entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum KnowledgeKind {
    Identity,
    Architecture,
    Feature,
    Component,
    Decision,
    RejectedApproach,
    Convention,
    Constraint,
    Issue,
    Status,
    Fact,
    Unknown,
}

impl KnowledgeKind {
    pub const ALL: [KnowledgeKind; 12] = [
        KnowledgeKind::Identity,
        KnowledgeKind::Architecture,
        KnowledgeKind::Feature,
        KnowledgeKind::Component,
        KnowledgeKind::Decision,
        KnowledgeKind::RejectedApproach,
        KnowledgeKind::Convention,
        KnowledgeKind::Constraint,
        KnowledgeKind::Issue,
        KnowledgeKind::Status,
        KnowledgeKind::Fact,
        KnowledgeKind::Unknown,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            KnowledgeKind::Identity => "identity",
            KnowledgeKind::Architecture => "architecture",
            KnowledgeKind::Feature => "feature",
            KnowledgeKind::Component => "component",
            KnowledgeKind::Decision => "decision",
            KnowledgeKind::RejectedApproach => "rejected_approach",
            KnowledgeKind::Convention => "convention",
            KnowledgeKind::Constraint => "constraint",
            KnowledgeKind::Issue => "issue",
            KnowledgeKind::Status => "status",
            KnowledgeKind::Fact => "fact",
            KnowledgeKind::Unknown => "unknown",
        }
    }

    /// Retrieval weight for this kind. Higher means more likely to be included
    /// in a context pack when the budget is tight.
    pub fn retrieval_weight(self) -> f64 {
        match self {
            KnowledgeKind::Identity => 1.25,
            KnowledgeKind::Constraint => 1.3,
            KnowledgeKind::Decision => 1.2,
            KnowledgeKind::Architecture => 1.15,
            KnowledgeKind::Convention => 1.1,
            KnowledgeKind::RejectedApproach => 1.05,
            KnowledgeKind::Issue => 1.0,
            KnowledgeKind::Feature => 0.95,
            KnowledgeKind::Component => 0.9,
            KnowledgeKind::Status => 0.9,
            KnowledgeKind::Fact => 0.85,
            KnowledgeKind::Unknown => 0.4,
        }
    }
}

impl fmt::Display for KnowledgeKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for KnowledgeKind {
    type Err = KernelError;

    fn from_str(value: &str) -> Result<Self> {
        match value.trim().to_ascii_lowercase().replace('-', "_").as_str() {
            "identity" => Ok(KnowledgeKind::Identity),
            "architecture" => Ok(KnowledgeKind::Architecture),
            "feature" => Ok(KnowledgeKind::Feature),
            "component" => Ok(KnowledgeKind::Component),
            "decision" => Ok(KnowledgeKind::Decision),
            "rejected_approach" | "rejected" => Ok(KnowledgeKind::RejectedApproach),
            "convention" => Ok(KnowledgeKind::Convention),
            "constraint" => Ok(KnowledgeKind::Constraint),
            "issue" => Ok(KnowledgeKind::Issue),
            "status" => Ok(KnowledgeKind::Status),
            "fact" => Ok(KnowledgeKind::Fact),
            "unknown" => Ok(KnowledgeKind::Unknown),
            other => Err(KernelError::InvalidInput(format!(
                "unknown knowledge kind `{other}`"
            ))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn provenance_round_trips() {
        for p in Provenance::ALL {
            assert_eq!(p.as_str().parse::<Provenance>().unwrap(), p);
        }
    }

    #[test]
    fn knowledge_kind_round_trips() {
        for k in KnowledgeKind::ALL {
            assert_eq!(k.as_str().parse::<KnowledgeKind>().unwrap(), k);
        }
    }

    #[test]
    fn imported_content_is_not_trusted() {
        assert!(!Provenance::ImportedUntrusted.is_trusted());
        assert!(!Provenance::Unknown.is_trusted());
        assert!(Provenance::VerifiedFact.is_trusted());
    }
}
