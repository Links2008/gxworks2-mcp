use crate::{
    handover::{EvidenceKey, EvidenceStore, LEGACY_EVIDENCE},
    il::{self, Ins},
    logic, validate, Res,
};
use chrono::{DateTime, Utc};
use fs2::FileExt;
use serde_json::{json, Value};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Write},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
use tempfile::NamedTempFile;

pub struct ProgramSnapshot {
    pub cpu: String,
    pub instructions: Vec<Ins>,
    pub comments: std::collections::BTreeMap<String, String>,
    pub chart: Option<Value>,
}

pub struct Workspace {
    pub(crate) snapshots: std::collections::BTreeMap<String, ProgramSnapshot>,
    pub root: PathBuf,
    pub(crate) evidence: EvidenceStore,
    file_sources: std::collections::BTreeMap<String, EvidenceKey>,
}
fn safe_name(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 64
        && s.as_bytes()[0].is_ascii_alphanumeric()
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
        && !s.ends_with('.')
        && ![
            "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7",
            "COM8", "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
        ]
        .contains(&s.split('.').next().unwrap().to_ascii_uppercase().as_str())
}
pub(crate) fn regular(path: &Path) -> Res<()> {
    if let Ok(meta) = fs::symlink_metadata(path) {
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            if meta.file_attributes() & 0x400 != 0 {
                return Err(format!("refusing reparse point {}", path.display()));
            }
        }
        if meta.is_symlink() {
            return Err(format!("refusing symbolic link {}", path.display()));
        }
    }
    Ok(())
}
pub(crate) fn read_optional(path: &Path) -> Res<Option<Vec<u8>>> {
    regular(path)?;
    match fs::read(path) {
        Ok(v) => Ok(Some(v)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.to_string()),
    }
}
pub fn atomic_write(path: &Path, data: &[u8]) -> Res<()> {
    regular(path)?;
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    let mut f = NamedTempFile::new_in(parent).map_err(|e| e.to_string())?;
    f.write_all(data)
        .and_then(|_| f.as_file().sync_all())
        .map_err(|e| e.to_string())?;
    f.persist(path).map_err(|e| e.to_string())?;
    Ok(())
}
pub type Files = Vec<(String, Vec<u8>)>;
pub fn device_comments(root: &Path) -> Res<std::collections::BTreeMap<String, String>> {
    let mut comments = std::collections::BTreeMap::new();
    if let Some(bytes) = read_optional(&root.join("devices.csv"))? {
        let text = std::str::from_utf8(&bytes)
            .map_err(|e| e.to_string())?
            .trim_start_matches('\u{feff}');
        for row in csv::ReaderBuilder::new()
            .has_headers(false)
            .flexible(true)
            .from_reader(text.as_bytes())
            .records()
        {
            let row = row.map_err(|e| e.to_string())?;
            if row.len() >= 2 && !row[0].trim().is_empty() {
                comments.insert(row[0].trim().to_uppercase(), row[1].trim().to_string());
            }
        }
    }
    Ok(comments)
}
pub fn staged_comments(
    root: &Path,
    new_comments: &std::collections::BTreeMap<String, String>,
) -> Res<Option<Vec<u8>>> {
    let mut comments = device_comments(root)?;
    for (k, v) in new_comments {
        comments.insert(k.trim().to_uppercase(), v.clone());
    }
    if comments.is_empty() {
        return Ok(None);
    }
    let mut w = csv::WriterBuilder::new()
        .has_headers(false)
        .from_writer(vec![0xef, 0xbb, 0xbf]);
    for (k, v) in comments {
        w.write_record([k, v]).map_err(|e| e.to_string())?;
    }
    Ok(Some(w.into_inner().map_err(|e| e.to_string())?))
}
pub fn install(root: &Path, files: &Files, create: bool, reset: bool) -> Res<()> {
    let mut names = std::collections::HashSet::new();
    for (file, _) in files {
        if file.is_empty()
            || file.ends_with(['.', ' '])
            || file
                .chars()
                .any(|c| c.is_control() || "<>:\"/\\|?*".contains(c))
            || !names.insert(file.to_lowercase())
        {
            return Err(format!("invalid or duplicate project filename: {file}"));
        }
    }
    let parent = root.parent().ok_or("invalid project root")?;
    if create || reset {
        let staged = tempfile::tempdir_in(parent).map_err(|e| e.to_string())?;
        let next = staged.path().join("new");
        fs::create_dir(&next).map_err(|e| e.to_string())?;
        for (k, v) in files {
            atomic_write(&next.join(k), v)?;
        }
        let backup = staged.path().join("old");
        if reset {
            fs::rename(root, &backup).map_err(|e| e.to_string())?;
        }
        if let Err(e) = fs::rename(next, root) {
            if reset {
                if let Err(rollback) = fs::rename(&backup, root) {
                    let retained = staged.keep();
                    return Err(format!(
                        "publish failed: {e}; recovery required at {}: {rollback}",
                        retained.display()
                    ));
                }
            }
            return Err(e.to_string());
        }
        return Ok(());
    }
    let previous: Vec<_> = files
        .iter()
        .map(|(name, _)| read_optional(&root.join(name)))
        .collect::<Res<_>>()?;
    for (i, (k, v)) in files.iter().enumerate() {
        if let Err(e) = atomic_write(&root.join(k), v) {
            let mut failed = Vec::new();
            for j in (0..i).rev() {
                let path = root.join(&files[j].0);
                let status = if let Some(old) = &previous[j] {
                    atomic_write(&path, old)
                } else {
                    fs::remove_file(&path).map_err(|e| e.to_string())
                };
                if let Err(err) = status {
                    failed.push(err)
                }
            }
            return Err(format!("{e}; rollback complete: {}", failed.is_empty()));
        }
    }
    Ok(())
}
impl Workspace {
    pub fn new(root: impl AsRef<Path>) -> Self {
        Self {
            evidence: LEGACY_EVIDENCE.clone(),
            file_sources: Default::default(),
            snapshots: Default::default(),
            root: std::path::absolute(root.as_ref())
                .unwrap_or_else(|_| root.as_ref().to_path_buf()),
        }
    }
    pub fn file_session(root: &Path, evidence: &EvidenceStore) -> Self {
        Self {
            evidence: evidence.clone(),
            ..Self::new(root)
        }
    }

    pub fn bind_source(&mut self, name: &str, path: &Path, block: &str, sha: &str) -> Res<()> {
        let key = EvidenceKey {
            path: path.canonicalize().map_err(|e| e.to_string())?,
            block: block.to_owned(),
            source_hash: sha.to_owned(),
        };
        self.file_sources.insert(name.to_owned(), key);
        Ok(())
    }

    pub fn bind_snapshot(&mut self, name: &str, source: ProgramSnapshot) {
        self.snapshots.insert(name.to_string(), source);
    }
    pub(crate) fn read_lock(&self, name: &str) -> Res<Option<File>> {
        if self.snapshots.contains_key(name) {
            Ok(None)
        } else {
            self.lock(name).map(Some)
        }
    }
    pub(crate) fn program(&self, name: &str) -> Res<(String, Vec<Ins>)> {
        match self.snapshots.get(name) {
            Some(s) => Ok((s.cpu.clone(), s.instructions.clone())),
            None => read_program(&self.project(name)?),
        }
    }
    pub(crate) fn comments(&self, name: &str) -> Res<std::collections::BTreeMap<String, String>> {
        match self.snapshots.get(name) {
            Some(s) => Ok(s.comments.clone()),
            None => device_comments(&self.project(name)?),
        }
    }
    pub(crate) fn evidence_key(&self, name: &str) -> Res<EvidenceKey> {
        if let Some(key) = self.file_sources.get(name) {
            return Ok(key.clone());
        }
        Ok(EvidenceKey {
            path: self
                .project(name)?
                .canonicalize()
                .map_err(|e| e.to_string())?,
            block: String::new(),
            source_hash: String::new(),
        })
    }
    pub fn project(&self, name: &str) -> Res<PathBuf> {
        if !safe_name(name) {
            return Err(format!("project name '{name}' is not allowed; use letters, digits, dot, dash or underscore (max 64 chars)"));
        }
        let parent = self.root.join("projects");
        regular(&parent)?;
        let dir = parent.join(name);
        regular(&dir)?;
        Ok(dir)
    }
    pub fn lock(&self, name: &str) -> Res<File> {
        let dir = self.project(name)?;
        let parent = dir.parent().unwrap();
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        let path = parent.join(format!(".{name}.patch.lock"));
        regular(&path)?;
        let mut file = OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(path)
            .map_err(|e| e.to_string())?;
        let end = Instant::now() + Duration::from_secs(10);
        loop {
            match FileExt::try_lock_exclusive(&file) {
                Ok(()) => break,
                Err(e) if e.kind() == io::ErrorKind::WouldBlock || e.raw_os_error() == Some(33) => {
                    if Instant::now() >= end {
                        return Err("Timed out acquiring project lock".into());
                    }
                    std::thread::sleep(Duration::from_millis(25))
                }
                Err(e) => return Err(e.to_string()),
            }
        }
        if file.metadata().map_err(|e| e.to_string())?.len() == 0 {
            file.write_all(&[0]).map_err(|e| e.to_string())?
        }
        Ok(file)
    }
    pub fn projects(&self) -> Res<Value> {
        let dir = self.root.join("projects");
        regular(&dir)?;
        fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let mut rows = Vec::new();
        for entry in fs::read_dir(dir).map_err(|e| e.to_string())? {
            let path = entry.map_err(|e| e.to_string())?.path();
            if !path.is_dir() || regular(&path).is_err() {
                continue;
            }
            let name = path.file_name().unwrap().to_string_lossy();
            if !safe_name(&name) {
                continue;
            }
            let f = path.join("program.il");
            if regular(&f).is_err() {
                continue;
            }
            let text = fs::read_to_string(&f).unwrap_or_default();
            let count = text
                .lines()
                .filter(|line| !matches!(il::parse_line(line), Ok(None)))
                .count();
            let modified = path
                .metadata()
                .and_then(|m| m.modified())
                .map(DateTime::<Utc>::from)
                .map(|t| t.to_rfc3339())
                .unwrap_or_default();
            rows.push(json!({"name":name,"instructions":count,"il_file":if f.exists(){Some(f)}else{None},"modified":modified}))
        }
        rows.sort_by(|a, b| a["name"].as_str().cmp(&b["name"].as_str()));
        Ok(json!({"workspace":self.root,"projects":rows}))
    }
}
pub fn read_program(root: &Path) -> Res<(String, Vec<Ins>)> {
    if !root.is_dir() {
        return Err(format!("project does not exist at {}", root.display()));
    }
    let meta = read_optional(&root.join("program.json"))?;
    let cpu = if let Some(meta) = meta {
        let v: Value = serde_json::from_slice(&meta).map_err(|e| e.to_string())?;
        let obj = v.as_object().ok_or("invalid project metadata")?;
        match obj.get("cpu") {
            None => "Q".into(),
            Some(v) => {
                let s = v.as_str().ok_or("invalid CPU metadata")?;
                if s.trim().is_empty() {
                    return Err("invalid CPU metadata".into());
                }
                s.into()
            }
        }
    } else {
        "Q".into()
    };
    let raw = read_optional(&root.join("program.il"))?.ok_or("程序源文件不存在")?;
    Ok((
        cpu,
        il::parse(std::str::from_utf8(&raw).map_err(|e| e.to_string())?)?,
    ))
}
pub fn staged_program(
    root: &Path,
    name: &str,
    cpu: &str,
    title: &str,
    p: &[Ins],
) -> Res<(Files, Value, Value)> {
    let text = il::render(p);
    let devices = il::devices(p);
    let r = logic::build(p, cpu.to_ascii_uppercase().starts_with("FX"))?;
    let (ascii, logic, rungs) = logic::views(&r);
    let metadata = json!({"project":name,"cpu":cpu,"title":title,"updatedAt":Utc::now().to_rfc3339(),"instructions":il::counts(p),"instructionCount":p.len(),"devices":devices,"rungs":rungs,"logic":logic,"ascii":ascii,"validation":validate::validate(p,cpu)});
    let files = vec![
        ("program.il".into(), format!("{text}\n").into_bytes()),
        (
            "program.json".into(),
            (serde_json::to_string_pretty(&metadata).unwrap() + "\n").into_bytes(),
        ),
    ];
    let mut names = vec!["program.il", "program.json"];
    if root.join("devices.csv").is_file() {
        names.push("devices.csv")
    }
    let report = json!({"project":name,"root":root,"instructions":p.len(),"devices":devices.len(),"bytes":text.chars().count(),"files":names});
    Ok((files, report, metadata))
}
