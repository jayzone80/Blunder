//! Single source of truth for fidelity tiers, triangle budgets, and faceting limits (§6).

use crate::dsl::AssetCategory;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FidelityTier {
    LowPoly,
    Mid,
    Production,
    High,
}

#[derive(Debug, Clone, Copy)]
pub struct TierSpec {
    pub tier: FidelityTier,
    pub name: &'static str,
    pub prop_min_tris: usize,
    pub prop_max_tris: Option<usize>,
    pub hero_min_tris: usize,
    pub hero_max_tris: Option<usize>,
    pub max_faceting_deg: Option<f64>,
    pub warn_razor_sharp: bool,
}

pub const ALL_TIERS: [TierSpec; 4] = [
    TierSpec {
        tier: FidelityTier::LowPoly,
        name: "low-poly",
        prop_min_tris: 100,
        prop_max_tris: Some(1_500),
        hero_min_tris: 1_000,
        hero_max_tris: Some(5_000),
        max_faceting_deg: None,
        warn_razor_sharp: false,
    },
    TierSpec {
        tier: FidelityTier::Mid,
        name: "mid",
        prop_min_tris: 1_000,
        prop_max_tris: Some(5_000),
        hero_min_tris: 5_000,
        hero_max_tris: Some(20_000),
        max_faceting_deg: Some(25.0),
        warn_razor_sharp: false,
    },
    TierSpec {
        tier: FidelityTier::Production,
        name: "production",
        prop_min_tris: 2_000,
        prop_max_tris: Some(15_000),
        hero_min_tris: 20_000,
        hero_max_tris: Some(80_000),
        max_faceting_deg: Some(12.0),
        warn_razor_sharp: true,
    },
    TierSpec {
        tier: FidelityTier::High,
        name: "high",
        prop_min_tris: 15_000,
        prop_max_tris: None,
        hero_min_tris: 80_000,
        hero_max_tris: None,
        max_faceting_deg: Some(6.0),
        warn_razor_sharp: true,
    },
];

impl FidelityTier {
    pub fn parse(s: &str) -> Result<Self, String> {
        match s.to_ascii_lowercase().as_str() {
            "low-poly" | "low_poly" | "lowpoly" => Ok(Self::LowPoly),
            "mid" | "medium" => Ok(Self::Mid),
            "production" | "prod" => Ok(Self::Production),
            "high" => Ok(Self::High),
            other => Err(format!(
                "unknown fidelity tier '{other}' (valid: low-poly, mid, production, high)"
            )),
        }
    }

    pub fn spec(self) -> &'static TierSpec {
        match self {
            Self::LowPoly => &ALL_TIERS[0],
            Self::Mid => &ALL_TIERS[1],
            Self::Production => &ALL_TIERS[2],
            Self::High => &ALL_TIERS[3],
        }
    }

    pub fn budget(self, category: AssetCategory) -> (usize, Option<usize>) {
        let s = self.spec();
        match category {
            AssetCategory::Prop => (s.prop_min_tris, s.prop_max_tris),
            AssetCategory::Hero => (s.hero_min_tris, s.hero_max_tris),
        }
    }
}
