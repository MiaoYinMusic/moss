//! The list of installed plugins and what scanning found out about them.

use std::path::{Path, PathBuf};

use moss_host::{PluginInfo, PluginKind, ScanError};

/// One installed bundle.
struct Entry {
    path: PathBuf,
    scan: Option<Result<Vec<PluginInfo>, ScanError>>,
}

#[derive(Default)]
pub struct Catalog {
    entries: Vec<Entry>,
}

/// One line of the plugin list.
#[derive(Clone, Debug)]
pub struct Row {
    pub name: String,
    /// The vendor, or why the plugin cannot be used.
    pub detail: String,
    pub target: Target,
}

#[derive(Clone, Debug)]
pub enum Target {
    /// Scanned and loadable.
    Plugin(PluginInfo),
    /// Not scanned yet, so its contents are unknown.
    Bundle(PathBuf),
    Unusable,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Filter {
    All,
    Only(PluginKind),
}

impl Catalog {
    pub fn new(paths: Vec<PathBuf>) -> Self {
        let entries = paths
            .into_iter()
            .map(|path| Entry { path, scan: None })
            .collect();
        Self { entries }
    }

    pub fn unscanned(&self) -> Vec<PathBuf> {
        self.entries
            .iter()
            .filter(|entry| entry.scan.is_none())
            .map(|entry| entry.path.clone())
            .collect()
    }

    /// Adds bundles from other folders, if they contain plugins.
    pub fn record(&mut self, path: &Path, result: Result<Vec<PluginInfo>, ScanError>) {
        if let Some(entry) = self.entries.iter_mut().find(|entry| entry.path == path) {
            entry.scan = Some(result);
        } else if result.is_ok() {
            let (path, scan) = (path.to_owned(), Some(result));
            self.entries.insert(0, Entry { path, scan });
        }
    }

    /// Lines whose name or vendor contains `query`, ignoring case. Plugins of
    /// unknown kind appear only under [`Filter::All`].
    pub fn rows(&self, filter: Filter, query: &str) -> Vec<Row> {
        let query = query.to_lowercase();
        self.entries
            .iter()
            .flat_map(Entry::rows)
            .filter(|row| match (filter, &row.target) {
                (Filter::All, _) => true,
                (Filter::Only(kind), Target::Plugin(info)) => info.kind() == kind,
                (Filter::Only(_), _) => false,
            })
            .filter(|row| {
                row.name.to_lowercase().contains(&query)
                    || row.detail.to_lowercase().contains(&query)
            })
            .collect()
    }
}

impl Entry {
    fn rows(&self) -> Vec<Row> {
        let file_name = || {
            let stem = self.path.file_stem().unwrap_or_default();
            stem.to_string_lossy().into_owned()
        };
        match &self.scan {
            None => vec![Row {
                name: file_name(),
                detail: String::new(),
                target: Target::Bundle(self.path.clone()),
            }],
            Some(Err(error)) => vec![Row {
                name: file_name(),
                detail: error.to_string(),
                target: Target::Unusable,
            }],
            Some(Ok(plugins)) => plugins
                .iter()
                .map(|info| Row {
                    name: info.name.clone(),
                    detail: info.vendor.clone(),
                    target: Target::Plugin(info.clone()),
                })
                .collect(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn info(name: &str, categories: &str) -> PluginInfo {
        PluginInfo {
            path: "/x.vst3".into(),
            class_id: [0; 16],
            name: name.into(),
            vendor: "Acme".into(),
            version: String::new(),
            categories: categories.into(),
        }
    }

    #[test]
    fn filters_by_kind_and_text() {
        let mut catalog = Catalog::new(vec!["/a/Shell.vst3".into(), "/a/New.vst3".into()]);
        catalog.record(
            Path::new("/a/Shell.vst3"),
            Ok(vec![
                info("Organ", "Instrument|Synth"),
                info("Echo", "Fx|Delay"),
            ]),
        );
        let names = |filter, query| -> Vec<String> {
            let rows = catalog.rows(filter, query);
            rows.into_iter().map(|row| row.name).collect()
        };
        assert_eq!(names(Filter::All, ""), ["Organ", "Echo", "New"]);
        assert_eq!(names(Filter::Only(PluginKind::Instrument), ""), ["Organ"]);
        assert_eq!(names(Filter::All, "ACME"), ["Organ", "Echo"]);
        assert_eq!(catalog.unscanned(), [PathBuf::from("/a/New.vst3")]);
    }

    #[test]
    fn plugins_from_other_folders_are_added() {
        let mut catalog = Catalog::new(vec!["/a/New.vst3".into()]);
        catalog.record(Path::new("/b/Nothing.vst3"), Err(ScanError::TimedOut));
        catalog.record(Path::new("/b/Organ.vst3"), Ok(vec![info("Organ", "Fx")]));
        let rows = catalog.rows(Filter::All, "");
        let names: Vec<_> = rows.iter().map(|row| row.name.as_str()).collect();
        assert_eq!(names, ["Organ", "New"]);
    }
}
