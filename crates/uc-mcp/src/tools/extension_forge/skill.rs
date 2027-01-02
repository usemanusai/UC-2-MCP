//! The skill trigger.
//!
//! `mcp_uc_autonomous_captcha_extension_forge` is a trigger for the
//! `autonomous-captcha-extension-forge` skill: the AI that discovered the
//! uncovered CAPTCHA develops the extension itself, following the SKILL.md
//! workflow, while the tool supplies the forge workspace, the live REA
//! evidence, the local OCR judge readings, the reinforcement-learning corpus
//! and the catalogue registration gate.
//!
//! The skill text is compiled into the binary from the repository's canonical
//! `skills/` tree, so the trigger can never drift from the skill file a runner
//! installs. A skills directory on disk (`skills_dir` argument or
//! `UC_FORGE_SKILLS_DIR`) overrides the embedded copy, which lets a runner
//! serve the skill file it actually has installed.

use std::path::{Path, PathBuf};

use serde_json::{json, Value};

use uc_env::solvers::sha256_hex;

/// Name of the skill the tool triggers.
pub const FORGE_SKILL: &str = "autonomous-captcha-extension-forge";
/// Reinforcement-learning skill the forge workflow builds on.
pub const RL_SKILL: &str = "autonomous-reinforcement-learning";
/// Full REA capture skill the evidence bundle comes from.
pub const REA_SKILL: &str = "autonomous-rea-full-capture";
/// Challenge-forge skill for the discovery side of the loop.
pub const CHALLENGE_FORGE_SKILL: &str = "autonomous-challenge-forge";
/// Environment variable naming a skills directory that overrides the
/// embedded SKILL.md files.
pub const SKILLS_DIR_ENV: &str = "UC_FORGE_SKILLS_DIR";

/// The canonical forge skill, compiled in from `skills/`.
pub const EMBEDDED_FORGE_SKILL: &str =
    include_str!("../../../../../skills/autonomous-captcha-extension-forge/SKILL.md");
/// The canonical reinforcement-learning skill, compiled in from `skills/`.
pub const EMBEDDED_RL_SKILL: &str =
    include_str!("../../../../../skills/autonomous-reinforcement-learning/SKILL.md");
/// The canonical full REA capture skill, compiled in from `skills/`.
pub const EMBEDDED_REA_SKILL: &str =
    include_str!("../../../../../skills/autonomous-rea-full-capture/SKILL.md");
/// The canonical challenge-forge skill, compiled in from `skills/`.
pub const EMBEDDED_CHALLENGE_FORGE_SKILL: &str =
    include_str!("../../../../../skills/autonomous-challenge-forge/SKILL.md");

const RELATED_SKILLS: [(&str, &str); 3] = [
    (RL_SKILL, EMBEDDED_RL_SKILL),
    (REA_SKILL, EMBEDDED_REA_SKILL),
    (CHALLENGE_FORGE_SKILL, EMBEDDED_CHALLENGE_FORGE_SKILL),
];

/// One resolved SKILL.md document.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkillDocument {
    /// Skill folder name (`autonomous-captcha-extension-forge`).
    pub name: String,
    /// Description from the frontmatter.
    pub description: String,
    /// Full SKILL.md text.
    pub content: String,
    /// SHA-256 of the text.
    pub sha256: String,
    /// `embedded` or `file`.
    pub source: String,
    /// File path when the document came from disk.
    pub path: Option<String>,
}

impl SkillDocument {
    /// JSON form for the trigger response.
    pub fn to_json(&self, include_content: bool) -> Value {
        let mut document = json!({
            "name": self.name,
            "description": self.description,
            "sha256": self.sha256,
            "source": self.source,
            "path": self.path,
            "bytes": self.content.len(),
        });
        if include_content {
            document["content"] = json!(self.content);
        }
        document
    }
}

/// Extract the `description` field from a SKILL.md frontmatter block.
///
/// The frontmatter is the `---`-fenced YAML head of the file. Only the
/// description is read here; the name is the folder name the file lives in.
pub fn frontmatter_description(content: &str) -> String {
    let mut lines = content.lines();
    if lines.next().map(str::trim) != Some("---") {
        return String::new();
    }
    let mut description = String::new();
    let mut collecting = false;
    for line in lines {
        let trimmed = line.trim();
        if trimmed == "---" {
            break;
        }
        if collecting {
            if line.starts_with(' ') || line.starts_with('\t') {
                if !description.is_empty() {
                    description.push(' ');
                }
                description.push_str(trimmed);
                continue;
            }
            break;
        }
        if let Some(rest) = trimmed.strip_prefix("description:") {
            let value = rest.trim();
            let value = if let Some(stripped) = value.strip_prefix('"') {
                stripped.strip_suffix('"').unwrap_or(stripped)
            } else if let Some(stripped) = value.strip_prefix('\'') {
                stripped.strip_suffix('\'').unwrap_or(stripped)
            } else {
                value
            };
            if value.is_empty() || value == ">" || value == "|" || value == ">-" || value == "|-" {
                collecting = true;
            } else {
                description = value.to_string();
            }
        }
    }
    description.trim().to_string()
}

/// The `## Phase ...` headings of a skill, in document order.
pub fn parse_phases(content: &str) -> Vec<String> {
    content
        .lines()
        .filter_map(|line| line.strip_prefix("## "))
        .map(str::trim)
        .filter(|heading| heading.starts_with("Phase "))
        .map(str::to_string)
        .collect()
}

/// Resolve one skill from an override directory, falling back to the
/// compiled-in text.
pub fn load_skill(name: &str, embedded: &str, skills_dir: Option<&Path>) -> SkillDocument {
    if let Some(directory) = skills_dir {
        let path = directory.join(name).join("SKILL.md");
        if let Ok(content) = std::fs::read_to_string(&path) {
            return SkillDocument {
                name: name.to_string(),
                description: frontmatter_description(&content),
                sha256: sha256_hex(content.as_bytes()),
                source: "file".to_string(),
                path: Some(path.display().to_string()),
                content,
            };
        }
    }
    SkillDocument {
        name: name.to_string(),
        description: frontmatter_description(embedded),
        sha256: sha256_hex(embedded.as_bytes()),
        source: "embedded".to_string(),
        path: None,
        content: embedded.to_string(),
    }
}

/// Skills directory from `UC_FORGE_SKILLS_DIR`, when set and non-empty.
pub fn skills_dir_from_env() -> Option<PathBuf> {
    std::env::var_os(SKILLS_DIR_ENV)
        .map(PathBuf::from)
        .filter(|path| !path.as_os_str().is_empty())
}

/// Resolve the forge skill and its related skills.
pub fn load_trigger(
    skills_dir: Option<&Path>,
    include_related_content: bool,
) -> (SkillDocument, Vec<SkillDocument>) {
    let forge = load_skill(FORGE_SKILL, EMBEDDED_FORGE_SKILL, skills_dir);
    let related = RELATED_SKILLS
        .iter()
        .map(|(name, embedded)| load_skill(name, embedded, skills_dir))
        .collect::<Vec<_>>();
    let _ = include_related_content;
    (forge, related)
}

/// Summary of the trigger payload: the skill, its related skills and the
/// phase list the forge session tracks.
pub fn trigger_json(
    skills_dir: Option<&Path>,
    include_related_content: bool,
) -> (SkillDocument, Value) {
    let (forge, related) = load_trigger(skills_dir, include_related_content);
    let phases = parse_phases(&forge.content);
    let payload = json!({
        "skill": {
            "name": forge.name,
            "description": forge.description,
            "sha256": forge.sha256,
            "source": forge.source,
            "path": forge.path,
            "bytes": forge.content.len(),
            "content": forge.content,
            "phases": phases,
            "related": related
                .iter()
                .map(|skill| skill.to_json(include_related_content))
                .collect::<Vec<_>>(),
        },
        "trigger": {
            "kind": "skill",
            "skill": FORGE_SKILL,
            "message": "Follow the returned SKILL.md. You are the AI that discovered this CAPTCHA family: you design and write the extension in the workspace's extension directory; this tool supplies the live REA evidence, the local OCR judge readings, the reinforcement-learning knowledge base and the live-trial gate that admits the extension to the solver catalogue.",
        },
    });
    (forge, payload)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_embedded_forge_skill_is_the_repository_skill_file() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../skills")
            .join(FORGE_SKILL)
            .join("SKILL.md");
        let on_disk = std::fs::read_to_string(&path).expect("skills file readable");
        assert_eq!(EMBEDDED_FORGE_SKILL, on_disk);
        let document = load_skill(FORGE_SKILL, EMBEDDED_FORGE_SKILL, None);
        assert_eq!(document.source, "embedded");
        assert_eq!(document.sha256, sha256_hex(on_disk.as_bytes()));
        assert!(document.description.contains("CAPTCHA"));
        assert!(document.name == FORGE_SKILL);
    }

    #[test]
    fn the_related_skills_are_compiled_in_and_resolvable() {
        let (forge, related) = load_trigger(None, false);
        assert_eq!(forge.name, FORGE_SKILL);
        let names: Vec<&str> = related.iter().map(|skill| skill.name.as_str()).collect();
        assert_eq!(names, vec![RL_SKILL, REA_SKILL, CHALLENGE_FORGE_SKILL]);
        for skill in &related {
            assert!(
                skill.description.len() > 20,
                "{} has no description",
                skill.name
            );
            assert!(skill.content.starts_with("---"));
            assert_eq!(skill.sha256.len(), 64);
        }
    }

    #[test]
    fn the_forge_skill_lists_its_phases() {
        let phases = parse_phases(EMBEDDED_FORGE_SKILL);
        assert!(
            phases.len() >= 5,
            "expected the skill's phases, got {phases:?}"
        );
        assert!(phases[0].starts_with("Phase 1"));
    }

    #[test]
    fn a_skills_directory_overrides_the_embedded_text() {
        let dir = tempfile::tempdir().unwrap();
        let skill_dir = dir.path().join(FORGE_SKILL);
        std::fs::create_dir_all(&skill_dir).unwrap();
        let content = "---\nname: autonomous-captcha-extension-forge\ndescription: \"override description\"\n---\n\n# Override\n\n## Phase 1 - One\n\nBody.\n";
        std::fs::write(skill_dir.join("SKILL.md"), content).unwrap();
        let document = load_skill(FORGE_SKILL, EMBEDDED_FORGE_SKILL, Some(dir.path()));
        assert_eq!(document.source, "file");
        assert_eq!(document.content, content);
        assert_eq!(document.description, "override description");
        assert_eq!(parse_phases(&document.content), vec!["Phase 1 - One"]);
        let (forge, payload) = trigger_json(Some(dir.path()), false);
        assert_eq!(forge.source, "file");
        assert_eq!(payload["skill"]["source"], "file");
        assert_eq!(payload["trigger"]["skill"], FORGE_SKILL);
    }

    #[test]
    fn frontmatter_descriptions_are_parsed_with_or_without_quotes() {
        let quoted = "---\nname: x\ndescription: \"quoted text\"\nmetadata:\n  mcps: uc\n---\nbody";
        assert_eq!(frontmatter_description(quoted), "quoted text");
        let plain = "---\nname: x\ndescription: plain text\n---\nbody";
        assert_eq!(frontmatter_description(plain), "plain text");
        let block =
            "---\nname: x\ndescription: >\n  folded\n  text\nmetadata:\n  mcps: uc\n---\nbody";
        assert_eq!(frontmatter_description(block), "folded text");
        assert_eq!(frontmatter_description("no frontmatter"), "");
    }
}
