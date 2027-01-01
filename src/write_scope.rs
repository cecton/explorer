//! How much of the host an agent turn may write, chosen per repository with `:writes`. It
//! guards against mistakes, not against a hostile agent: see `sandbox` for what it leaves open.

/// `projects` is saved as this choice and looked up when a turn starts, so a session follows
/// the configuration; a directory the user typed stays the one they typed.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WriteScope {
    #[default]
    Anywhere,
    /// The repository, and these directories.
    Repository(Vec<camino::Utf8PathBuf>),
    /// The repository, the configured projects directory, and these directories.
    Projects(Vec<camino::Utf8PathBuf>),
}

pub const USAGE: &str = "usage: writes [anywhere | repository [dir...] | projects [dir...]]";

impl WriteScope {
    /// Reads what follows `:writes`; its directories must pass [`WriteScope::directories`].
    pub(crate) fn parse(
        text: &str,
        style: &crate::util::path_style::PathStyle,
        configured: &[String],
    ) -> Result<Self, String> {
        let mut words = text.split_whitespace();
        let name = words.next();
        let mut listed = Vec::new();
        for word in words {
            let dir = style
                .expand(word)
                .ok_or_else(|| format!("{word}: no home directory is known"))?;
            if !listed.contains(&dir) {
                listed.push(dir);
            }
        }
        let scope = match name {
            Some("anywhere") if listed.is_empty() => Self::Anywhere,
            Some("repository") => Self::Repository(listed),
            Some("projects") => Self::Projects(listed),
            _ => return Err(USAGE.to_string()),
        };
        scope.directories(style, configured)?;
        Ok(scope)
    }

    /// The directories to keep writable beside the repository, `None` when nothing is limited,
    /// or why one of them cannot be. `configured` is the `writable` of `config.kdl`.
    pub(crate) fn directories(
        &self,
        style: &crate::util::path_style::PathStyle,
        configured: &[String],
    ) -> Result<Option<Vec<camino::Utf8PathBuf>>, String> {
        let (projects, listed) = match self {
            Self::Anywhere => return Ok(None),
            Self::Repository(listed) => (None, listed),
            Self::Projects(listed) => {
                let projects = style.projects().ok_or(
                    "writes: no `projects` directory is configured; set it in config.kdl, then \
                     :restart",
                )?;
                (Some(projects.to_owned()), listed)
            }
        };
        let mut directories: Vec<_> = projects.into_iter().chain(listed.iter().cloned()).collect();
        for dir in &directories {
            check(dir).map_err(|why| format!("writes: {why}"))?;
        }
        for word in configured {
            let refused = |why| format!("writes: `writable` in config.kdl: {why}");
            let dir = style
                .expand(word)
                .ok_or_else(|| refused(format!("{word}: no home directory is known")))?;
            check(&dir).map_err(refused)?;
            directories.push(dir);
        }
        Ok(Some(directories))
    }

    /// The setting with the paths it stands for now.
    pub(crate) fn describe(
        &self,
        style: &crate::util::path_style::PathStyle,
        configured: &[String],
    ) -> String {
        let (mut text, listed): (String, &[camino::Utf8PathBuf]) = match self {
            Self::Anywhere => ("anywhere".to_string(), &[]),
            Self::Repository(listed) => ("repository".to_string(), listed),
            Self::Projects(listed) => {
                let projects = match style.projects() {
                    Some(projects) => style.display_absolute(projects),
                    None => "not configured".to_string(),
                };
                (format!("projects ({projects})"), listed)
            }
        };
        for dir in listed {
            text.push(' ');
            text.push_str(&style.display_absolute(dir));
        }
        if *self != Self::Anywhere && !configured.is_empty() {
            text.push_str(" + config.kdl:");
            for word in configured {
                text.push(' ');
                match style.expand(word) {
                    Some(dir) => text.push_str(&style.display_absolute(&dir)),
                    None => text.push_str(word),
                }
            }
        }
        text
    }
}

fn check(dir: &camino::Utf8Path) -> Result<(), String> {
    if !dir.is_absolute() {
        return Err(format!("{dir} is not an absolute path"));
    }
    let real = std::fs::canonicalize(dir).map_err(|error| format!("{dir}: {error}"))?;
    if !real.is_dir() {
        return Err(format!("{dir} is not a directory"));
    }
    // A turn's private `/tmp` would hide it.
    if real.starts_with("/tmp") {
        return Err(format!(
            "{dir} is under /tmp, which a turn may write already and may see as its own"
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::util::path_style::PathStyle;
    use crate::util::test_support::temp_root_in_target;

    #[test]
    fn a_setting_is_read_with_its_directories_expanded() {
        let (_tmp, home) = temp_root_in_target("writes-");
        std::fs::create_dir_all(home.join("work")).unwrap();
        std::fs::create_dir_all(home.join("repos")).unwrap();
        let style = PathStyle::new(Some("~/repos"), Some(&home));
        let parse = |text: &str| WriteScope::parse(text, &style, &[]);
        assert_eq!(parse("anywhere"), Ok(WriteScope::Anywhere));
        assert_eq!(parse("repository"), Ok(WriteScope::Repository(Vec::new())));
        let listed = parse(&format!("repository ~/work {home}/work")).unwrap();
        assert_eq!(listed, WriteScope::Repository(vec![home.join("work")]));
        assert_eq!(listed.describe(&style, &[]), "repository ~/work");
        let projects = parse("projects ~/work").unwrap();
        assert_eq!(projects, WriteScope::Projects(vec![home.join("work")]));
        assert_eq!(projects.describe(&style, &[]), "projects (~/repos) ~/work");
        for refused in ["", "here", "anywhere ~/work"] {
            assert_eq!(parse(refused), Err(USAGE.to_string()), "{refused}");
        }
    }

    #[test]
    fn a_directory_that_cannot_be_kept_writable_is_refused() {
        let (_tmp, home) = temp_root_in_target("writes-");
        std::fs::write(home.join("file"), "").unwrap();
        let style = PathStyle::new(Some("~/gone"), Some(&home));
        let refusal = |text: &str| WriteScope::parse(text, &style, &[]).unwrap_err();
        assert!(refusal("repository work").contains("not an absolute path"));
        assert!(refusal("repository ~/missing").contains("No such file"));
        assert!(refusal("repository ~/file").contains("not a directory"));
        assert!(refusal("repository /tmp").contains("under /tmp"));
        assert!(refusal("projects").contains("gone"));
        let unset = PathStyle::new(None, Some(&home));
        let error = WriteScope::parse("projects", &unset, &[]).unwrap_err();
        assert!(error.contains("no `projects` directory"), "{error}");
    }

    #[test]
    fn the_configured_directories_join_every_limited_setting() {
        let (_tmp, home) = temp_root_in_target("writes-");
        for dir in ["repos", "cache", "work"] {
            std::fs::create_dir_all(home.join(dir)).unwrap();
        }
        let style = PathStyle::new(Some("~/repos"), Some(&home));
        let configured = ["~/cache".to_string()];
        let listed = WriteScope::Repository(vec![home.join("work")]);
        assert_eq!(
            listed.directories(&style, &configured),
            Ok(Some(vec![home.join("work"), home.join("cache")]))
        );
        assert_eq!(
            listed.describe(&style, &configured),
            "repository ~/work + config.kdl: ~/cache"
        );
        assert_eq!(
            WriteScope::Projects(Vec::new()).directories(&style, &configured),
            Ok(Some(vec![home.join("repos"), home.join("cache")]))
        );

        let missing = ["~/missing".to_string()];
        let error = listed.directories(&style, &missing).unwrap_err();
        assert!(
            error.contains("config.kdl") && error.contains("missing"),
            "{error}"
        );
        assert_eq!(WriteScope::Anywhere.directories(&style, &missing), Ok(None));
        assert_eq!(WriteScope::Anywhere.describe(&style, &missing), "anywhere");
    }

    #[test]
    fn a_saved_projects_follows_the_configuration() {
        let (_tmp, home) = temp_root_in_target("writes-");
        for dir in ["repos", "code"] {
            std::fs::create_dir_all(home.join(dir)).unwrap();
        }
        let json = serde_json::to_string(&WriteScope::Projects(Vec::new())).unwrap();
        assert!(!json.contains("repos"), "{json}");
        let saved: WriteScope = serde_json::from_str(&json).unwrap();
        for dir in ["repos", "code"] {
            let style = PathStyle::new(Some(&format!("~/{dir}")), Some(&home));
            assert_eq!(
                saved.directories(&style, &[]),
                Ok(Some(vec![home.join(dir)]))
            );
        }
    }
}
