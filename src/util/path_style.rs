//! The one short way to write a project's path, for the session list and the top bar alike.

/// A path as the user's layout sees it. The variants are in the order a list shows them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum ProjectPath {
    /// Relative to the projects directory.
    Project(camino::Utf8PathBuf),
    /// Relative to the home directory; empty for the home directory itself.
    Home(camino::Utf8PathBuf),
    Other(camino::Utf8PathBuf),
}

impl ProjectPath {
    fn rank(&self) -> u8 {
        match self {
            Self::Project(_) => 0,
            Self::Home(_) => 1,
            Self::Other(_) => 2,
        }
    }

    fn path(&self) -> &camino::Utf8Path {
        match self {
            Self::Project(path) | Self::Home(path) | Self::Other(path) => path,
        }
    }
}

impl std::fmt::Display for ProjectPath {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Home(rel) if rel.as_str().is_empty() => f.write_str("~"),
            Self::Home(rel) => write!(f, "~/{rel}"),
            Self::Project(path) | Self::Other(path) => f.write_str(path.as_str()),
        }
    }
}

impl Ord for ProjectPath {
    /// Kind first, then the text ignoring case, so `Build` does not sort before `acephei`.
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        let text = |path: &Self| path.path().as_str().to_lowercase();
        self.rank()
            .cmp(&other.rank())
            .then_with(|| text(self).cmp(&text(other)))
            .then_with(|| self.path().cmp(other.path()))
    }
}

impl PartialOrd for ProjectPath {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

/// The directories a path is written relative to, canonical like the roots it classifies.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct PathStyle {
    projects: Option<camino::Utf8PathBuf>,
    home: Option<camino::Utf8PathBuf>,
}

fn canonical(path: &camino::Utf8Path) -> camino::Utf8PathBuf {
    path.canonicalize_utf8().unwrap_or_else(|_| path.to_owned())
}

/// `text` with a leading `~` as `home`, `None` when it needs a home and there is none.
fn expand_home(text: &str, home: Option<&camino::Utf8Path>) -> Option<camino::Utf8PathBuf> {
    match text.strip_prefix('~') {
        Some("") => home.map(camino::Utf8Path::to_owned),
        Some(rest) if rest.starts_with('/') => Some(home?.join(rest.trim_start_matches('/'))),
        _ => Some(camino::Utf8PathBuf::from(text)),
    }
}

impl PathStyle {
    /// `projects` is the config's text, with a leading `~` standing for the home directory;
    /// such a value is dropped when no home is known, since it would stay a relative path.
    pub(crate) fn new(projects: Option<&str>, home: Option<&camino::Utf8Path>) -> Self {
        let projects = projects.and_then(|text| {
            let expanded = expand_home(text, home);
            if expanded.is_none() {
                tracing::warn!("projects {text:?} ignored: no home directory");
            }
            Some(canonical(&expanded?))
        });
        Self {
            projects,
            home: home.map(canonical),
        }
    }

    pub(crate) fn from_env(projects: Option<&str>) -> Self {
        let home = directories::BaseDirs::new().and_then(|dirs| {
            camino::Utf8PathBuf::from_path_buf(dirs.home_dir().to_path_buf()).ok()
        });
        Self::new(projects, home.as_deref())
    }

    pub(crate) fn expand(&self, text: &str) -> Option<camino::Utf8PathBuf> {
        expand_home(text, self.home.as_deref())
    }

    /// `path` as a shell reads it: `~` for home, but never relative to the projects directory.
    pub(crate) fn display_absolute(&self, path: &camino::Utf8Path) -> String {
        match &self.home {
            Some(home) => match path.strip_prefix(home) {
                Ok(rel) => ProjectPath::Home(rel.to_owned()).to_string(),
                Err(_) => path.to_string(),
            },
            None => path.to_string(),
        }
    }

    pub(crate) fn projects(&self) -> Option<&camino::Utf8Path> {
        self.projects.as_deref()
    }

    /// Whole path components only, so `~/repos-old/x` is not `-old/x`; the projects directory
    /// comes first, since it usually lies under home. The projects directory itself is `Home`.
    pub(crate) fn classify(&self, path: &camino::Utf8Path) -> ProjectPath {
        let under = |base: &Option<camino::Utf8PathBuf>| {
            let rel = path.strip_prefix(base.as_deref()?).ok()?;
            Some(rel.to_owned())
        };
        if let Some(rel) = under(&self.projects).filter(|rel| !rel.as_str().is_empty()) {
            return ProjectPath::Project(rel);
        }
        match under(&self.home) {
            Some(rel) => ProjectPath::Home(rel),
            None => ProjectPath::Other(path.to_owned()),
        }
    }

    /// Explorer started in the home directory itself is only a launcher for the session picker.
    pub(crate) fn is_home(&self, path: &camino::Utf8Path) -> bool {
        matches!(self.classify(path), ProjectPath::Home(rel) if rel.as_str().is_empty())
    }

    pub(crate) fn display(&self, path: &camino::Utf8Path) -> String {
        self.classify(path).to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn style() -> PathStyle {
        PathStyle {
            projects: Some("/home/me/repos".into()),
            home: Some("/home/me".into()),
        }
    }

    #[test]
    fn a_path_is_written_by_the_first_directory_that_holds_it() {
        let style = style();
        let shown = |path: &str| style.display(camino::Utf8Path::new(path));
        assert_eq!(shown("/home/me/repos/explorer"), "explorer");
        assert_eq!(shown("/home/me/repos/group/app"), "group/app");
        assert_eq!(shown("/home/me/work/app"), "~/work/app");
        assert_eq!(shown("/home/me"), "~");
        assert_eq!(shown("/srv/app"), "/srv/app");
    }

    #[test]
    fn only_whole_components_match_and_the_projects_directory_is_home() {
        let style = style();
        let shown = |path: &str| style.display(camino::Utf8Path::new(path));
        assert_eq!(shown("/home/me/repos-old/x"), "~/repos-old/x");
        assert_eq!(shown("/home/meow/x"), "/home/meow/x");
        assert_eq!(shown("/home/me/repos"), "~/repos");
        let outside = PathStyle {
            projects: Some("/srv/repos".into()),
            home: Some("/home/me".into()),
        };
        assert_eq!(outside.display("/srv/repos".into()), "/srv/repos");
        assert_eq!(PathStyle::default().display("/a".into()), "/a");
    }

    #[test]
    fn only_the_home_directory_itself_is_home() {
        let style = style();
        assert!(style.is_home("/home/me".into()));
        assert!(!style.is_home("/home/me/repos/x".into()));
        assert!(!style.is_home("/home/me/work".into()));
        assert!(!style.is_home("/srv/app".into()));
        let projects_at_home = PathStyle {
            projects: Some("/home/me".into()),
            home: Some("/home/me".into()),
        };
        assert!(projects_at_home.is_home("/home/me".into()));
        assert!(!projects_at_home.is_home("/home/me/x".into()));
    }

    #[test]
    fn kinds_sort_projects_then_home_then_other_ignoring_case() {
        let style = style();
        let mut paths = [
            "/srv/app",
            "/home/me/work/app",
            "/home/me/repos/Build",
            "/home/me/repos/acephei",
            "/home/me",
        ]
        .map(|path| style.classify(camino::Utf8Path::new(path)));
        paths.sort();
        let shown: Vec<String> = paths.iter().map(ToString::to_string).collect();
        assert_eq!(shown, ["acephei", "Build", "~", "~/work/app", "/srv/app"]);
    }

    #[test]
    fn a_home_relative_projects_directory_is_ignored_without_a_home() {
        assert_eq!(PathStyle::new(Some("~/repos"), None).projects(), None);
        assert_eq!(PathStyle::new(Some("~"), None).projects(), None);
    }

    #[test]
    fn configured_directories_are_expanded_and_canonical() {
        let dir = tempfile::tempdir().unwrap();
        let home = camino::Utf8PathBuf::from_path_buf(dir.path().canonicalize().unwrap()).unwrap();
        std::fs::create_dir_all(home.join("real/app")).unwrap();
        std::os::unix::fs::symlink(home.join("real"), home.join("repos")).unwrap();
        let style = PathStyle::new(Some("~/repos"), Some(&home));
        assert_eq!(style.projects(), Some(home.join("real").as_path()));
        assert_eq!(style.display(&home.join("real/app")), "app");
    }
}
