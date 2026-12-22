//! Domain: categories, business rules and the triage engine, with no IO.
//!
//! Nothing here reads the network, the disk or the clock (Arq 3): the
//! callers read what the rules need and pass it in.

pub mod category;
pub mod facts;
pub mod sensitive;
pub mod triage;

#[cfg(test)]
mod tests {
    /// Every source file of the crate, so the test below sees new ones too.
    const SOURCES: [(&str, &str); 19] = [
        ("lib.rs", include_str!("lib.rs")),
        ("category.rs", include_str!("category.rs")),
        ("facts.rs", include_str!("facts.rs")),
        ("facts/auth.rs", include_str!("facts/auth.rs")),
        ("facts/domain.rs", include_str!("facts/domain.rs")),
        ("facts/html.rs", include_str!("facts/html.rs")),
        ("facts/snippet.rs", include_str!("facts/snippet.rs")),
        ("facts/style.rs", include_str!("facts/style.rs")),
        ("sensitive.rs", include_str!("sensitive.rs")),
        ("triage.rs", include_str!("triage.rs")),
        ("triage/answer.rs", include_str!("triage/answer.rs")),
        ("triage/cutoffs.rs", include_str!("triage/cutoffs.rs")),
        ("triage/headers.rs", include_str!("triage/headers.rs")),
        ("triage/lists.rs", include_str!("triage/lists.rs")),
        ("triage/local.rs", include_str!("triage/local.rs")),
        ("triage/patterns.rs", include_str!("triage/patterns.rs")),
        ("triage/protected.rs", include_str!("triage/protected.rs")),
        ("triage/security.rs", include_str!("triage/security.rs")),
        (
            "triage/security/lookalike.rs",
            include_str!("triage/security/lookalike.rs"),
        ),
    ];

    #[test]
    fn the_domain_has_no_network_disk_or_clock() {
        // Split so this file does not match itself.
        let banned = [
            ["std::", "fs"].concat(),
            ["std::", "net"].concat(),
            ["std::", "io"].concat(),
            ["std::", "env"].concat(),
            ["std::", "process"].concat(),
            ["System", "Time"].concat(),
            ["Inst", "ant"].concat(),
            ["include_", "bytes!"].concat(),
            ["toki", "o"].concat(),
            ["reqw", "est"].concat(),
        ];
        for (name, text) in SOURCES {
            for word in &banned {
                assert!(!text.contains(word.as_str()), "{name} uses {word}");
            }
        }
    }

    #[test]
    fn every_source_file_is_checked() {
        let modules = SOURCES.iter().filter(|(name, _)| *name != "lib.rs").count();
        let declared = include_str!("lib.rs")
            .lines()
            .filter(|line| line.starts_with("pub mod "))
            .count();
        let nested = [
            include_str!("triage.rs"),
            include_str!("facts.rs"),
            include_str!("triage/security.rs"),
        ]
        .iter()
        .flat_map(|text| text.lines())
        .filter(|line| {
            ["mod ", "pub mod ", "pub(crate) mod "]
                .iter()
                .any(|start| line.starts_with(start))
                && !line.contains("tests")
        })
        .count();
        assert_eq!(modules, declared + nested);
    }

    #[test]
    fn the_only_dependencies_are_html5ever_and_serde() {
        let manifest = include_str!("../Cargo.toml");
        let dependencies = manifest
            .split("[dependencies]")
            .nth(1)
            .and_then(|rest| rest.split("\n[").next())
            .unwrap_or_default();
        let names: Vec<_> = dependencies
            .lines()
            .filter_map(|line| line.split('=').next())
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .collect();
        assert_eq!(names, ["html5ever", "serde"]);
    }
}
