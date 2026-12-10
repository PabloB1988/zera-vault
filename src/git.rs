//! Backup automático de la bóveda usando Git local.
//! Toda la historia se guarda dentro de la carpeta `.git` de la bóveda.

use serde::Serialize;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

#[derive(Clone, Debug, Serialize)]
pub struct GitCommit {
    pub hash: String,
    pub message: String,
    pub date: String,
    pub files: Vec<String>,
}

fn run(dir: &Path, args: &[&str]) -> Result<String, String> {
    let output = Command::new("git")
        .args(args)
        .current_dir(dir)
        .output()
        .map_err(|e| format!("No se pudo ejecutar git: {e}"))?;
    if output.status.success() {
        Ok(String::from_utf8_lossy(&output.stdout).to_string())
    } else {
        let stderr_owned = String::from_utf8_lossy(&output.stderr);
        let stderr = stderr_owned.trim();
        Err(if stderr.is_empty() {
            "git devolvió un error".to_string()
        } else {
            stderr.to_string()
        })
    }
}

pub fn git_available() -> bool {
    Command::new("git")
        .arg("--version")
        .output()
        .map(|out| out.status.success())
        .unwrap_or(false)
}

pub fn is_repo(dir: &Path) -> bool {
    dir.join(".git").exists()
}

/// Inicializa el repositorio con una identidad local, sin depender de la config global.
pub fn init_repo(dir: &Path) -> Result<(), String> {
    if !git_available() {
        return Err("Git no está instalado".to_string());
    }
    if !is_repo(dir) {
        run(dir, &["init", "--quiet"])?;
        run(dir, &["config", "user.name", "Zera"])?;
        run(dir, &["config", "user.email", "zera@local"])?;
    }
    Ok(())
}

/// Devuelve la cantidad de archivos con cambios sin confirmar.
pub fn changed_count(dir: &Path) -> usize {
    run(dir, &["status", "--porcelain"])
        .map(|out| out.lines().count())
        .unwrap_or(0)
}

/// Confirma todos los cambios. Devuelve el hash corto, o `None` si no había cambios.
pub fn commit(dir: &Path, message: &str) -> Result<Option<String>, String> {
    init_repo(dir)?;
    if changed_count(dir) == 0 {
        return Ok(None);
    }
    run(dir, &["add", "-A"])?;
    run(dir, &["commit", "--quiet", "-m", message])?;
    Ok(Some(
        run(dir, &["rev-parse", "--short", "HEAD"])
            .unwrap_or_default()
            .trim()
            .to_string(),
    ))
}

/// Devuelve los últimos commits con sus archivos modificados.
pub fn log(dir: &Path, limit: usize) -> Vec<GitCommit> {
    let limit = limit.to_string();
    let raw = run(
        dir,
        &[
            "log",
            "-n",
            &limit,
            "--pretty=format:%h%x1f%s%x1f%cd",
            "--date=short",
            "--name-only",
        ],
    )
    .unwrap_or_default();

    let mut commits: Vec<GitCommit> = Vec::new();
    for line in raw.lines() {
        if line.is_empty() {
            continue;
        }
        if let Some((hash, rest)) = line.split_once('\x1f') {
            let mut parts = rest.splitn(2, '\x1f');
            let message = parts.next().unwrap_or("").to_string();
            let date = parts.next().unwrap_or("").to_string();
            commits.push(GitCommit {
                hash: hash.to_string(),
                message,
                date,
                files: Vec::new(),
            });
        } else if let Some(last) = commits.last_mut() {
            last.files.push(line.to_string());
        }
    }
    commits
}

/// Recupera una versión antigua de un archivo como una nota nueva, sin sobrescribir nada.
pub fn restore_to_note(dir: &Path, hash: &str, relative: &str) -> Result<PathBuf, String> {
    let content = run(dir, &["show", &format!("{hash}:{relative}")])?;
    let source = dir.join(relative);
    let stem = source
        .file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| "nota".to_string());
    let extension = source.extension().and_then(|e| e.to_str()).unwrap_or("md");
    let short = &hash[..hash.len().min(8)];
    let mut dest = dir.join(format!("{stem}-{short}.{extension}"));
    let mut counter = 1;
    while dest.exists() {
        dest = dir.join(format!("{stem}-{short}-{counter}.{extension}"));
        counter += 1;
    }
    fs::write(&dest, content).map_err(|e| format!("No se pudo restaurar: {e}"))?;
    Ok(dest)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{SystemTime, UNIX_EPOCH};

    static COUNTER: AtomicU64 = AtomicU64::new(0);

    /// Identificador único aunque varias pruebas corran en paralelo.
    fn unique_suffix() -> String {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let counter = COUNTER.fetch_add(1, Ordering::Relaxed);
        format!("{nanos}-{counter}")
    }

    fn temp_vault() -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "zera-git-test-{}-{}",
            std::process::id(),
            unique_suffix()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn init_and_commit_creates_history() {
        if !git_available() {
            return;
        }
        let dir = temp_vault();
        fs::write(dir.join("nota.md"), "# Primera\n").unwrap();
        let hash = commit(&dir, "primera").unwrap().unwrap();
        assert!(!hash.is_empty());
        assert_eq!(changed_count(&dir), 0);
        assert!(commit(&dir, "sin cambios").unwrap().is_none());

        fs::write(dir.join("nota.md"), "# Segunda\n").unwrap();
        commit(&dir, "segunda").unwrap();
        let history = log(&dir, 10);
        assert_eq!(history.len(), 2);
        assert_eq!(history[0].message, "segunda");
        assert_eq!(history[1].message, "primera");
        assert!(history[1].files.iter().any(|f| f == "nota.md"));
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn restore_creates_new_note_without_overwriting() {
        if !git_available() {
            return;
        }
        let dir = temp_vault();
        fs::write(dir.join("nota.md"), "# Vieja\n").unwrap();
        commit(&dir, "vieja").unwrap();
        fs::write(dir.join("nota.md"), "# Nueva\n").unwrap();
        commit(&dir, "nueva").unwrap();
        let old = log(&dir, 10).last().unwrap().hash.clone();
        let restored = restore_to_note(&dir, &old, "nota.md").unwrap();
        assert_eq!(fs::read_to_string(&restored).unwrap(), "# Vieja\n");
        assert_eq!(
            fs::read_to_string(dir.join("nota.md")).unwrap(),
            "# Nueva\n"
        );
        fs::remove_dir_all(&dir).ok();
    }
}
