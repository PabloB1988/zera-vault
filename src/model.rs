use std::path::PathBuf;

#[derive(Clone)]
pub struct NoteLink {
    pub target_name: String,
    pub label: String,
    pub target: Option<PathBuf>,
}

#[derive(Clone)]
pub struct WikiLink {
    pub target_name: String,
    pub label: String,
}
