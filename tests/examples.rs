use std::path::Path;

use blunder::check::{CheckConfig, Severity};
use blunder::export::gltf::build_glb_bytes;
use blunder::info::compute_asset_info;
use blunder::{load_and_eval, run_check_with_tier};

#[test]
fn all_example_assets_pass_check_meet_budget_and_build_deterministically() {
    let examples = [
        ("examples/crate/crate.blu", None),
        ("examples/mug/mug.blu", Some(1i64)), // verify genus 1!
        ("examples/cart/cart.blu", None),
        ("examples/vehicle/vehicle.blu", None),
        ("examples/mining_ship/mining_ship.blu", None),
    ];

    for (path_str, expected_genus) in examples {
        let path = Path::new(path_str);
        let asset = load_and_eval(path, None)
            .unwrap_or_else(|e| panic!("failed to load {path_str}: {e:?}"));
        let report = run_check_with_tier(&asset, None, CheckConfig::default());
        let errs: Vec<_> = report
            .diagnostics
            .iter()
            .filter(|d| d.severity == Severity::Error)
            .collect();
        assert!(errs.is_empty(), "{path_str} had validation errors: {errs:#?}");

        let info = compute_asset_info(&asset, None);
        let ts = info
            .tier_status
            .as_ref()
            .unwrap_or_else(|| panic!("{path_str} missing declared tier"));
        assert_eq!(
            ts.verdict, "ok",
            "{path_str} failed tier budget: {}",
            ts.note
        );

        if let Some(g) = expected_genus {
            assert_eq!(
                info.submeshes[0].2.genus,
                Some(g),
                "{path_str} expected genus {g}"
            );
        }

        let glb1 = build_glb_bytes(&asset).unwrap();
        let glb2 = build_glb_bytes(&asset).unwrap();
        assert_eq!(glb1, glb2, "{path_str} GLB output must be deterministic");
    }
}
