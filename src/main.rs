use eframe::Storage;
use eframe::egui;
use egui_commonmark::{CommonMarkCache, CommonMarkViewer};
use notes_core::ai::{keychain_delete, keychain_get, keychain_set, stream_ai};
use notes_core::git::{self, GitCommit};
use notes_core::model::NoteLink;
use notes_core::vault::{
    apply_tags, collect_markdown as collect_markdown_core, contains_word, extract_tags,
    parse_ai_tags, parse_ai_title, parse_frontmatter, parse_links, parse_wiki_links,
    rename_wiki_links, render_template, replace_wiki_query, sanitize_note_name, timestamp_slug,
    today_ymd, wiki_query_at,
};
use regex::Regex;
#[cfg(feature = "desktop-screenshot")]
use screenshots::Screen;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::mpsc;
use std::time::{Duration, Instant};

const VAULT_STORAGE_KEY: &str = "last_vault";
const AI_BASE_STORAGE_KEY: &str = "ai_base_url";
const AI_MODEL_STORAGE_KEY: &str = "ai_model";
const THEME_STORAGE_KEY: &str = "theme_mode";
const FONT_SIZE_STORAGE_KEY: &str = "ui_font_size";
const GIT_ENABLED_STORAGE_KEY: &str = "git_backup_enabled";
const GIT_INTERVAL_STORAGE_KEY: &str = "git_backup_interval";
const SYNC_REMOTE: &str = "root@77.216.139.36:/var/lib/docker/volumes/oi81nmfghfrgfvpdqraxxbbx-zera-vault/_data/";

enum AiMessage {
    Delta(String),
    Done,
}

#[derive(Clone, Copy, PartialEq, Default)]
enum ThemeMode {
    #[default]
    Dark,
    Light,
}

#[derive(Clone, PartialEq, Default)]
enum GraphFilter {
    #[default]
    All,
    Neighborhood,
    Tag(String),
    Folder(String),
}

#[derive(Clone, Copy, PartialEq, Default)]
enum AiAction {
    #[default]
    Chat,
    Suggest,
    Tags,
    Title,
    Polish,
}

fn main() -> eframe::Result<()> {
    let args: Vec<String> = env::args().collect();
    let mut screenshot_path = None;

    for i in 0..args.len() {
        if args[i] == "--screenshot" && i + 1 < args.len() {
            screenshot_path = Some(args[i + 1].clone());
        }
    }

    let mut native_options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1200.0, 780.0])
            .with_min_inner_size([900.0, 600.0]),
        ..Default::default()
    };

    if screenshot_path.is_some() {
        native_options.viewport = native_options
            .viewport
            .with_active(false)
            .with_visible(true);

        #[cfg(target_os = "windows")]
        {
            use eframe::egui::viewport::WindowLevel;
            native_options.viewport = native_options
                .viewport
                .with_window_level(WindowLevel::AlwaysOnBottom);
        }
    }

    eframe::run_native(
        "Zera",
        native_options,
        Box::new(|cc| {
            cc.egui_ctx.set_visuals(egui::Visuals::dark());
            cc.egui_ctx.style_mut(|style| {
                style.spacing.item_spacing = egui::vec2(8.0, 6.0);
            });

            let mut app = ObsidianApp::default();

            if let Some(storage) = cc.storage {
                if let Some(path) = eframe::get_value::<PathBuf>(storage, VAULT_STORAGE_KEY) {
                    app.notes_dir = Some(path);
                    app.refresh_notes();
                }
                if let Some(base) = eframe::get_value::<String>(storage, AI_BASE_STORAGE_KEY) {
                    app.ai_base_url = base;
                }
                if let Some(model) = eframe::get_value::<String>(storage, AI_MODEL_STORAGE_KEY) {
                    app.ai_model = model;
                }
                if let Some(theme) = eframe::get_value::<String>(storage, THEME_STORAGE_KEY) {
                    app.theme = if theme == "light" {
                        ThemeMode::Light
                    } else {
                        ThemeMode::Dark
                    };
                }
                if let Some(size) = eframe::get_value::<f32>(storage, FONT_SIZE_STORAGE_KEY)
                    && (10.0..=22.0).contains(&size)
                {
                    app.ui_font_size = size;
                }
                if let Some(enabled) = eframe::get_value::<bool>(storage, GIT_ENABLED_STORAGE_KEY) {
                    app.git_enabled = enabled;
                }
                if let Some(interval) = eframe::get_value::<u32>(storage, GIT_INTERVAL_STORAGE_KEY)
                    && (1..=1440).contains(&interval)
                {
                    app.git_interval_minutes = interval;
                }
            }
            app.load_saved_ai_key();

            if let Some(path) = screenshot_path {
                app.screenshot_mode = true;
                app.screenshot_file = Some(path);
            }
            Box::new(app)
        }),
    )
}

struct ObsidianApp {
    notes_dir: Option<PathBuf>,
    notes: Vec<PathBuf>,
    selected_note: Option<PathBuf>,
    note_content: String,
    outgoing: Vec<NoteLink>,
    backlinks: Vec<PathBuf>,
    graph_nodes: Vec<GraphNode>,
    graph_zoom: f32,
    graph_offset: egui::Vec2,
    graph_needs_fit: bool,
    graph_dragging: Option<PathBuf>,
    graph_panning: bool,
    graph_filter: GraphFilter,
    vault_index: HashMap<String, PathBuf>,
    note_links: HashMap<PathBuf, Vec<PathBuf>>,
    note_contents: HashMap<PathBuf, String>,
    search_query: String,
    new_note_name: String,
    dirty: bool,
    dirty_since: Option<Instant>,
    status: String,
    screenshot_mode: bool,
    screenshot_file: Option<String>,
    frames_passed: u32,
    panel_mode: PanelMode,
    show_graph_view: bool,
    link_regex: Regex,
    preview_mode: bool,
    commonmark_cache: CommonMarkCache,
    new_folder_name: String,
    rename_target: Option<PathBuf>,
    rename_name: String,
    delete_target: Option<PathBuf>,
    quick_capture_open: bool,
    quick_capture_focus: bool,
    quick_capture_text: String,
    wiki_cursor: usize,
    pending_cursor: Option<usize>,
    command_palette_open: bool,
    command_query: String,
    command_focus: bool,
    tag_filter: Option<String>,
    note_tags: HashMap<PathBuf, Vec<String>>,
    ai_visible: bool,
    ai_api_key: String,
    ai_base_url: String,
    ai_model: String,
    ai_question: String,
    ai_result: String,
    ai_suggested_links: Vec<String>,
    ai_suggested_tags: Vec<String>,
    ai_suggested_title: Option<String>,
    ai_action: AiAction,
    ai_status: String,
    ai_pending: bool,
    ai_rx: Option<mpsc::Receiver<Result<AiMessage, String>>>,
    theme: ThemeMode,
    ui_font_size: f32,
    templates: Vec<PathBuf>,
    selected_template: Option<PathBuf>,
    git_enabled: bool,
    git_interval_minutes: u32,
    git_last_commit: Option<Instant>,
    git_status: String,
    git_pending: usize,
    git_history: Vec<GitCommit>,
    git_history_open: bool,
    sync_pending: bool,
    sync_upload: bool,
    sync_rx: Option<mpsc::Receiver<Result<String, String>>>,
}

impl Default for ObsidianApp {
    fn default() -> Self {
        Self {
            notes_dir: None,
            notes: Vec::new(),
            selected_note: None,
            note_content: String::new(),
            outgoing: Vec::new(),
            backlinks: Vec::new(),
            graph_nodes: Vec::new(),
            graph_zoom: 1.0,
            graph_offset: egui::Vec2::ZERO,
            graph_needs_fit: true,
            graph_dragging: None,
            graph_panning: false,
            graph_filter: GraphFilter::All,
            vault_index: HashMap::new(),
            note_links: HashMap::new(),
            note_contents: HashMap::new(),
            search_query: String::new(),
            new_note_name: String::new(),
            dirty: false,
            dirty_since: None,
            status: String::new(),
            screenshot_mode: false,
            screenshot_file: None,
            frames_passed: 0,
            panel_mode: PanelMode::Explorer,
            show_graph_view: false,
            link_regex: Regex::new(r"\[\[([^\]]+)\]\]").unwrap(),
            preview_mode: false,
            commonmark_cache: CommonMarkCache::default(),
            new_folder_name: String::new(),
            rename_target: None,
            rename_name: String::new(),
            delete_target: None,
            quick_capture_open: false,
            quick_capture_focus: false,
            quick_capture_text: String::new(),
            wiki_cursor: 0,
            pending_cursor: None,
            command_palette_open: false,
            command_query: String::new(),
            command_focus: false,
            tag_filter: None,
            note_tags: HashMap::new(),
            ai_visible: false,
            ai_api_key: String::new(),
            ai_base_url: "https://omni.palito-77-216-139-36.sslip.io/api/v1".to_string(),
            ai_model: "auto/coding:free".to_string(),
            ai_question: String::new(),
            ai_result: String::new(),
            ai_suggested_links: Vec::new(),
            ai_suggested_tags: Vec::new(),
            ai_suggested_title: None,
            ai_action: AiAction::Chat,
            ai_status: String::new(),
            ai_pending: false,
            ai_rx: None,
            theme: ThemeMode::Dark,
            ui_font_size: 14.0,
            templates: Vec::new(),
            selected_template: None,
            git_enabled: false,
            git_interval_minutes: 15,
            git_last_commit: None,
            git_status: String::new(),
            git_pending: 0,
            git_history: Vec::new(),
            git_history_open: false,
            sync_pending: false,
            sync_upload: false,
            sync_rx: None,
        }
    }
}

#[derive(PartialEq, Default)]
enum PanelMode {
    #[default]
    Explorer,
    Connections,
    Settings,
}

struct GraphNode {
    path: PathBuf,
    pos: egui::Pos2,
    links: Vec<PathBuf>,
}

/// Trae las notas del VPS a la bóveda local sin borrar las notas locales.
fn sync_notes_from_server(local: &Path) -> Result<String, String> {
    let home = env::var("HOME").unwrap_or_default();
    let ssh_expr =
        format!("ssh -i {home}/.ssh/oracle_vps -o StrictHostKeyChecking=no -o BatchMode=yes");
    let destination = format!("{}/", local.display());
    let output = Command::new("rsync")
        .args([
            "-a",
            "--exclude=.git/",
            "--exclude=.zera/",
            "-e",
            &ssh_expr,
            SYNC_REMOTE,
            &destination,
        ])
        .output()
        .map_err(|e| format!("No se pudo ejecutar rsync: {e}"))?;
    if !output.status.success() {
        let detail = String::from_utf8_lossy(&output.stderr).trim().to_string();
        return Err(if detail.is_empty() {
            format!("rsync falló ({})", output.status)
        } else {
            detail
        });
    }
    let transferred = String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter(|line| line.trim_end().ends_with(".md"))
        .count();
    Ok(if transferred == 0 {
        "sin cambios".to_string()
    } else {
        format!("{transferred} nota(s) nuevas o actualizadas")
    })
}

/// Sube notas del PC al VPS sin borrar nada de la bóveda remota.
fn sync_notes_to_server(local: &Path) -> Result<String, String> {
    let home = env::var("HOME").unwrap_or_default();
    let ssh_expr =
        format!("ssh -i {home}/.ssh/oracle_vps -o StrictHostKeyChecking=no -o BatchMode=yes");
    let source = format!("{}/", local.display());
    let output = Command::new("rsync")
        .args([
            "-a",
            "--exclude=.git/",
            "--exclude=.zera/",
            "-e",
            &ssh_expr,
            &source,
            SYNC_REMOTE,
        ])
        .output()
        .map_err(|e| format!("No se pudo ejecutar rsync: {e}"))?;
    if !output.status.success() {
        let detail = String::from_utf8_lossy(&output.stderr).trim().to_string();
        return Err(if detail.is_empty() {
            format!("rsync falló ({})", output.status)
        } else {
            detail
        });
    }
    let transferred = String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter(|line| line.trim_end().ends_with(".md"))
        .count();
    Ok(if transferred == 0 {
        "sin cambios".to_string()
    } else {
        format!("{transferred} nota(s) enviadas al VPS")
    })
}

impl eframe::App for ObsidianApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.apply_appearance(ctx);

        if ctx.input(|input| input.viewport().close_requested()) {
            if self.dirty {
                self.save_note();
            }
            if self.dirty {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                self.dirty_since = Some(Instant::now());
            }
        }

        if self.dirty {
            let now = Instant::now();
            let since = *self.dirty_since.get_or_insert(now);
            if now.duration_since(since) >= Duration::from_millis(1500) {
                self.save_note();
                if self.dirty {
                    self.dirty_since = Some(Instant::now());
                }
            } else {
                ctx.request_repaint_after(Duration::from_millis(200));
            }
        } else {
            self.dirty_since = None;
        }

        self.poll_ai();
        if self.ai_pending {
            ctx.request_repaint_after(Duration::from_millis(150));
        }
        self.poll_sync();
        if self.sync_pending {
            ctx.request_repaint_after(Duration::from_millis(150));
        }

        let save_shortcut = egui::KeyboardShortcut::new(egui::Modifiers::COMMAND, egui::Key::S);
        if ctx.input_mut(|i| i.consume_shortcut(&save_shortcut)) {
            self.save_note();
        }
        let capture_shortcut = egui::KeyboardShortcut::new(egui::Modifiers::COMMAND, egui::Key::K);
        if ctx.input_mut(|i| i.consume_shortcut(&capture_shortcut)) {
            self.quick_capture_open = true;
            self.quick_capture_focus = true;
        }
        let command_shortcut = egui::KeyboardShortcut::new(egui::Modifiers::COMMAND, egui::Key::P);
        if ctx.input_mut(|i| i.consume_shortcut(&command_shortcut)) {
            self.command_palette_open = true;
            self.command_query.clear();
            self.command_focus = true;
        }

        if self.screenshot_mode {
            self.frames_passed += 1;
            #[cfg(feature = "desktop-screenshot")]
            if self.frames_passed == 10
                && let Some(path) = &self.screenshot_file
            {
                if let Ok(screens) = Screen::all()
                    && let Some(screen) = screens.first()
                    && let Ok(image) = screen.capture()
                {
                    let _ = image.save(path);
                }
                std::process::exit(0);
            }
            #[cfg(not(feature = "desktop-screenshot"))]
            if self.frames_passed == 10 {
                eprintln!("Captura de pantalla no disponible en este build.");
                std::process::exit(2);
            }
            ctx.request_repaint();
        }

        let can_sync = self.notes_dir.is_some() && !self.sync_pending;
        let sync_status = self.status.clone();
        egui::TopBottomPanel::top("sync_bar").show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new("Bóveda").strong());
                if ui
                    .add_enabled(can_sync, egui::Button::new("Traer del VPS"))
                    .clicked()
                {
                    self.sync_from_server();
                }
                if ui
                    .add_enabled(can_sync, egui::Button::new("Enviar al VPS"))
                    .clicked()
                {
                    self.sync_to_server();
                }
                if self.sync_pending {
                    ui.spinner();
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if !sync_status.is_empty() {
                        ui.label(egui::RichText::new(sync_status).small().weak());
                    }
                });
            });
        });

        egui::SidePanel::left("file_explorer_v3")
            .resizable(true)
            .default_width(270.0)
            .show(ctx, |ui| {
                ui.vertical_centered(|ui| {
                    ui.add_space(10.0);
                    ui.heading("Bóveda");
                    if let Some(dir) = &self.notes_dir {
                        ui.add(
                            egui::Label::new(
                                egui::RichText::new(dir.display().to_string())
                                    .small()
                                    .weak(),
                            )
                            .truncate(true),
                        );
                    }
                });
                ui.add_space(10.0);

                if ui.button("Abrir Bóveda").clicked()
                    && let Some(path) = rfd::FileDialog::new().pick_folder()
                {
                    self.notes_dir = Some(path);
                    self.refresh_notes();
                }

                ui.horizontal(|ui| {
                    if ui.button("＋ Nota").clicked() {
                        self.create_note(None);
                    }
                    if ui.button("📅 Diaria").clicked() {
                        self.create_daily_note();
                    }
                });

                if !self.templates.is_empty() {
                    ui.label(egui::RichText::new("Plantillas").small().weak());
                    ui.horizontal_wrapped(|ui| {
                        for template in self.templates.clone() {
                            let name = template
                                .file_stem()
                                .map(|stem| stem.to_string_lossy().to_string())
                                .unwrap_or_default();
                            let active =
                                self.selected_template.as_deref() == Some(template.as_path());
                            if ui.selectable_label(active, name).clicked() {
                                self.selected_template = if active { None } else { Some(template) };
                            }
                        }
                    });
                    if let Some(template) = &self.selected_template {
                        let name = template
                            .file_stem()
                            .map(|stem| stem.to_string_lossy().to_string())
                            .unwrap_or_default();
                        ui.label(
                            egui::RichText::new(format!("La próxima nota usará «{name}»"))
                                .small()
                                .weak(),
                        );
                    }
                }

                ui.horizontal(|ui| {
                    ui.add(
                        egui::TextEdit::singleline(&mut self.new_note_name)
                            .hint_text("Nombre de nota")
                            .desired_width(140.0),
                    );
                    if ui.button("Crear").clicked() {
                        let name = self.new_note_name.clone();
                        self.create_note(Some(&name));
                        self.new_note_name.clear();
                    }
                });
                ui.horizontal(|ui| {
                    ui.add(
                        egui::TextEdit::singleline(&mut self.new_folder_name)
                            .hint_text("Nueva carpeta")
                            .desired_width(120.0),
                    );
                    if ui.button("＋ Carpeta").clicked() {
                        let name = self.new_folder_name.clone();
                        self.create_folder(&name);
                    }
                });

                ui.horizontal(|ui| {
                    ui.add(
                        egui::TextEdit::singleline(&mut self.search_query).hint_text("Buscar..."),
                    );
                    if !self.search_query.is_empty() && ui.button("×").clicked() {
                        self.search_query.clear();
                    }
                });

                ui.separator();

                ui.horizontal_wrapped(|ui| {
                    ui.selectable_value(&mut self.panel_mode, PanelMode::Explorer, "Archivos");
                    ui.selectable_value(&mut self.panel_mode, PanelMode::Connections, "Conexiones");
                    ui.selectable_value(&mut self.panel_mode, PanelMode::Settings, "Ajustes");
                });
                if ui.button("🕸 Abrir grafo").clicked() {
                    self.show_graph_view = true;
                    self.graph_needs_fit = true;
                }
                if ui.button("⌕ Comandos").clicked() {
                    self.command_palette_open = true;
                    self.command_query.clear();
                    self.command_focus = true;
                }
                let ai_label = if self.ai_visible {
                    "✨ Cerrar asistente"
                } else {
                    "✨ Asistente IA"
                };
                if ui.selectable_label(self.ai_visible, ai_label).clicked() {
                    self.ai_visible = !self.ai_visible;
                }

                ui.separator();

                match self.panel_mode {
                    PanelMode::Explorer => self.show_explorer(ui),
                    PanelMode::Connections => self.show_connections(ui),
                    PanelMode::Settings => self.show_settings(ui),
                }

                if !self.status.is_empty() {
                    ui.separator();
                    let status = self.status.clone();
                    ui.label(egui::RichText::new(status).color(egui::Color32::YELLOW));
                }
            });

        egui::CentralPanel::default().show(ctx, |ui| {
            if self.show_graph_view {
                self.show_graph(ui);
                return;
            }

            if let Some(note_path) = &self.selected_note {
                let note_name = note_path
                    .strip_prefix(self.notes_dir.as_deref().unwrap_or(Path::new("")))
                    .unwrap_or(note_path)
                    .display()
                    .to_string();

                ui.horizontal(|ui| {
                    ui.add(
                        egui::Label::new(egui::RichText::new(&note_name).strong()).truncate(true),
                    );
                    if self.dirty {
                        ui.label(egui::RichText::new("●").color(egui::Color32::YELLOW));
                    }
                });
                ui.horizontal(|ui| {
                    if ui.button("Guardar").clicked() {
                        self.save_note();
                    }
                    ui.toggle_value(&mut self.preview_mode, "👁 Vista Previa");
                });
                ui.separator();

                egui::ScrollArea::vertical().show(ui, |ui| {
                    if self.preview_mode {
                        self.show_preview(ui);
                    } else {
                        self.show_editor(ui);
                    }
                });
            } else {
                ui.vertical_centered(|ui| {
                    ui.add_space(70.0);
                    ui.heading("Tu bóveda está lista");
                    ui.add_space(8.0);
                    ui.label("Abre una carpeta y selecciona una nota para comenzar.");
                    ui.add_space(4.0);
                    ui.label(
                        egui::RichText::new("Usa [[nombre]] para conectar notas.")
                            .weak()
                            .small(),
                    );
                });
            }
        });
        self.show_ai_window(ctx);
        self.show_ai_dock(ctx);
        self.show_quick_capture(ctx);
        self.show_note_dialogs(ctx);
        self.show_command_palette(ctx);
        self.show_git_history(ctx);
    }

    fn save(&mut self, storage: &mut dyn Storage) {
        if let Some(dir) = &self.notes_dir {
            eframe::set_value(storage, VAULT_STORAGE_KEY, dir);
        }
        eframe::set_value(storage, AI_BASE_STORAGE_KEY, &self.ai_base_url);
        eframe::set_value(storage, AI_MODEL_STORAGE_KEY, &self.ai_model);
        let theme = match self.theme {
            ThemeMode::Dark => "dark",
            ThemeMode::Light => "light",
        };
        eframe::set_value(storage, THEME_STORAGE_KEY, &theme);
        eframe::set_value(storage, FONT_SIZE_STORAGE_KEY, &self.ui_font_size);
        eframe::set_value(storage, GIT_ENABLED_STORAGE_KEY, &self.git_enabled);
        eframe::set_value(
            storage,
            GIT_INTERVAL_STORAGE_KEY,
            &self.git_interval_minutes,
        );
    }
}

impl ObsidianApp {
    fn collect_markdown(dir: &Path, out: &mut Vec<PathBuf>) {
        collect_markdown_core(dir, out);
    }

    fn templates_dir(&self) -> Option<PathBuf> {
        self.notes_dir
            .as_ref()
            .map(|dir| dir.join(".zera").join("templates"))
    }

    /// Crea plantillas básicas la primera vez y carga las disponibles.
    fn ensure_default_templates(&mut self) {
        let Some(dir) = self.templates_dir() else {
            self.templates.clear();
            return;
        };
        if !dir.exists() {
            if fs::create_dir_all(&dir).is_err() {
                return;
            }
            let defaults = [
                (
                    "Predica.md",
                    "---\ntipo: predica\nfecha: {{fecha}}\ntags: #predica\n---\n\n# {{titulo}}\n\n## Texto base\n\n## Ideas sueltas\n- \n\n## Próximo paso\n- \n",
                ),
                (
                    "Proyecto.md",
                    "---\ntipo: proyecto\nfecha: {{fecha}}\ntags: #proyecto\n---\n\n# {{titulo}}\n\n## Objetivo\n\n## Tareas\n- [ ] \n\n## Recursos\n- [[]]\n",
                ),
                (
                    "Nota rápida.md",
                    "---\ntipo: nota\nfecha: {{fecha}}\n---\n\n# {{titulo}}\n\n",
                ),
            ];
            for (name, body) in defaults {
                let _ = fs::write(dir.join(name), body);
            }
        }
        self.refresh_templates();
    }

    fn refresh_templates(&mut self) {
        let Some(dir) = self.templates_dir() else {
            self.templates.clear();
            return;
        };
        let mut templates = Vec::new();
        if let Ok(entries) = fs::read_dir(&dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                if path.extension().and_then(|e| e.to_str()) == Some("md") {
                    templates.push(path);
                }
            }
        }
        templates.sort();
        self.templates = templates;
        if self
            .selected_template
            .as_ref()
            .is_some_and(|path| !self.templates.contains(path))
        {
            self.selected_template = None;
        }
    }

    fn refresh_git_history(&mut self) {
        if let Some(dir) = &self.notes_dir
            && git::is_repo(dir)
        {
            self.git_history = git::log(dir, 20);
            self.git_pending = git::changed_count(dir);
        } else {
            self.git_history.clear();
            self.git_pending = 0;
        }
    }

    /// Confirma los cambios de la bóveda si el backup está activo.
    fn git_backup(&mut self, reason: &str, throttle: bool) {
        if !self.git_enabled {
            return;
        }
        let Some(dir) = self.notes_dir.clone() else {
            return;
        };
        if throttle
            && self.git_last_commit.is_some_and(|last| {
                last.elapsed() < Duration::from_secs(self.git_interval_minutes as u64 * 60)
            })
        {
            return;
        }
        if !git::git_available() {
            self.git_status = "Git no está instalado".to_string();
            return;
        }
        match git::commit(&dir, &format!("Zera: {reason}")) {
            Ok(Some(hash)) => {
                self.git_status = format!("Backup {hash} guardado");
                self.git_last_commit = Some(Instant::now());
                self.refresh_git_history();
            }
            Ok(None) => {}
            Err(e) => self.git_status = format!("Error de Git: {e}"),
        }
    }

    fn git_init_now(&mut self) {
        let Some(dir) = self.notes_dir.clone() else {
            self.git_status = "Abre una bóveda primero".to_string();
            return;
        };
        match git::init_repo(&dir) {
            Ok(()) => {
                self.git_status = "Repositorio Git listo".to_string();
                self.refresh_git_history();
            }
            Err(e) => self.git_status = format!("Error de Git: {e}"),
        }
    }

    fn sync_from_server(&mut self) {
        self.start_sync(false);
    }

    fn sync_to_server(&mut self) {
        self.start_sync(true);
    }

    fn start_sync(&mut self, upload: bool) {
        if self.sync_pending {
            return;
        }
        let Some(dir) = self.notes_dir.clone() else {
            self.status = "Abre una bóveda primero".to_string();
            return;
        };
        if self.dirty {
            self.save_note();
        }
        self.sync_pending = true;
        self.sync_upload = upload;
        self.status = if upload {
            "Enviando notas al VPS…".to_string()
        } else {
            "Trayendo notas del VPS…".to_string()
        };
        let (tx, rx) = mpsc::channel();
        self.sync_rx = Some(rx);
        std::thread::spawn(move || {
            let result = if upload {
                sync_notes_to_server(&dir)
            } else {
                sync_notes_from_server(&dir)
            };
            let _ = tx.send(result);
        });
    }

    fn poll_sync(&mut self) {
        let Some(rx) = self.sync_rx.as_ref() else {
            return;
        };
        match rx.try_recv() {
            Ok(Ok(message)) => {
                self.sync_rx = None;
                self.sync_pending = false;
                self.status = if self.sync_upload {
                    format!("Enviado al VPS: {message}")
                } else {
                    format!("Traído del VPS: {message}")
                };
                self.refresh_notes();
                self.refresh_backlinks();
            }
            Ok(Err(e)) => {
                self.sync_rx = None;
                self.sync_pending = false;
                self.status = format!("No se pudo sincronizar: {e}");
            }
            Err(mpsc::TryRecvError::Empty) => {}
            Err(mpsc::TryRecvError::Disconnected) => {
                self.sync_rx = None;
                self.sync_pending = false;
                self.status = "Sincronización interrumpida".to_string();
            }
        }
    }

    fn git_commit_now(&mut self) {
        let Some(dir) = self.notes_dir.clone() else {
            self.git_status = "Abre una bóveda primero".to_string();
            return;
        };
        match git::commit(&dir, "Zera: guardado manual") {
            Ok(Some(hash)) => {
                self.git_status = format!("Backup {hash} guardado");
                self.git_last_commit = Some(Instant::now());
                self.refresh_git_history();
            }
            Ok(None) => self.git_status = "No hay cambios para guardar".to_string(),
            Err(e) => self.git_status = format!("Error de Git: {e}"),
        }
    }

    fn refresh_notes(&mut self) {
        if self.notes_dir.as_ref().is_some_and(|dir| dir.is_dir()) {
            self.ensure_default_templates();
        }
        let mut notes = Vec::new();
        if let Some(dir) = &self.notes_dir {
            if dir.is_dir() {
                Self::collect_markdown(dir, &mut notes);
                notes.sort();
                self.status.clear();
            } else {
                self.status = format!("Bóveda no válida: {}", dir.display());
            }
        }
        if self.notes != notes {
            self.graph_needs_fit = true;
        }
        self.notes = notes;

        if let Some(selected) = self.selected_note.clone()
            && !self.notes.contains(&selected)
        {
            self.selected_note = None;
            self.note_content.clear();
            self.outgoing.clear();
            self.backlinks.clear();
            self.dirty = false;
        }

        self.refresh_git_history();
        self.reindex();
    }

    fn reindex(&mut self) {
        self.vault_index.clear();
        self.note_links.clear();
        self.note_contents.clear();
        self.note_tags.clear();

        for path in &self.notes {
            if let Some(stem) = path.file_stem().and_then(|s| s.to_str()) {
                self.vault_index
                    .entry(stem.to_string())
                    .or_insert_with(|| path.clone());
            }
        }

        for path in &self.notes {
            let content = fs::read_to_string(path).unwrap_or_default();
            self.note_contents.insert(path.clone(), content.clone());
            self.note_tags.insert(path.clone(), extract_tags(&content));
            let raw_links = parse_links(&self.link_regex, &content);
            let resolved = raw_links
                .iter()
                .filter_map(|name| self.vault_index.get(name).cloned())
                .collect();
            self.note_links.insert(path.clone(), resolved);
        }

        let active_tag_missing = self.tag_filter.as_ref().is_some_and(|tag| {
            !self
                .note_tags
                .values()
                .any(|tags| tags.iter().any(|value| value == tag))
        });
        if active_tag_missing {
            self.tag_filter = None;
        }

        if let Some(content) = self
            .selected_note
            .as_ref()
            .and_then(|selected| self.note_contents.get(selected))
            .cloned()
        {
            self.update_links_from_content(&content);
        }

        self.rebuild_graph();
        self.refresh_backlinks();
    }

    fn rebuild_graph(&mut self) {
        let previous: HashMap<PathBuf, egui::Pos2> = self
            .graph_nodes
            .iter()
            .map(|node| (node.path.clone(), node.pos))
            .collect();

        if previous.len() != self.notes.len() {
            self.graph_needs_fit = true;
        }

        self.graph_nodes = self
            .notes
            .iter()
            .enumerate()
            .map(|(i, path)| {
                let pos = previous.get(path).copied().unwrap_or_else(|| {
                    // Golden-angle spiral: keeps nodes spread without a hard-coded center.
                    let angle = i as f32 * 2.399_963_7;
                    let radius = 52.0 * (i as f32).sqrt();
                    egui::pos2(angle.cos() * radius, angle.sin() * radius)
                });
                GraphNode {
                    path: path.clone(),
                    pos,
                    links: self.note_links.get(path).cloned().unwrap_or_default(),
                }
            })
            .collect();
    }

    fn refresh_backlinks(&mut self) {
        self.backlinks.clear();
        if let Some(selected) = &self.selected_note {
            for (path, links) in &self.note_links {
                if links.iter().any(|target| target == selected) {
                    self.backlinks.push(path.clone());
                }
            }
            self.backlinks.sort();
        }
    }

    fn unlinked_mentions(&self) -> Vec<(PathBuf, String)> {
        let Some(selected) = &self.selected_note else {
            return Vec::new();
        };
        let Some(stem) = selected
            .file_stem()
            .map(|stem| stem.to_string_lossy().into_owned())
        else {
            return Vec::new();
        };
        let mut mentions = Vec::new();
        for path in &self.notes {
            if path == selected {
                continue;
            }
            if self
                .note_links
                .get(path)
                .map(|links| links.contains(selected))
                .unwrap_or(false)
            {
                continue;
            }
            let Some(content) = self.note_contents.get(path) else {
                continue;
            };
            if !contains_word(content, &stem) {
                continue;
            }
            let excerpt = content
                .lines()
                .find(|line| line.to_lowercase().contains(&stem.to_lowercase()))
                .unwrap_or("")
                .trim()
                .chars()
                .take(120)
                .collect::<String>();
            mentions.push((path.clone(), excerpt));
        }
        mentions.sort_by(|a, b| a.0.cmp(&b.0));
        mentions
    }

    fn create_note(&mut self, name: Option<&str>) {
        let template = self.selected_template.clone();
        self.selected_template = None;
        self.create_note_with_template(name, template);
    }

    fn create_note_with_template(&mut self, name: Option<&str>, template: Option<PathBuf>) {
        if self.dirty {
            self.save_note();
            if self.dirty {
                return;
            }
        }
        let dir = match self.notes_dir.clone() {
            Some(dir) => dir,
            None => {
                self.status = "Abre una bóveda primero".to_string();
                return;
            }
        };

        let base = match name {
            Some(name) if !name.trim().is_empty() => sanitize_note_name(name),
            _ => timestamp_slug(),
        };
        let mut path = dir.join(format!("{}.md", base));
        let mut counter = 1;
        while path.exists() {
            path = dir.join(format!("{}-{}.md", base, counter));
            counter += 1;
        }

        let stem = path
            .file_stem()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_else(|| base.clone());
        let (year, month, day) = today_ymd();
        let content = match template {
            Some(template) => {
                let raw =
                    fs::read_to_string(&template).unwrap_or_else(|_| format!("# {}\n\n", stem));
                render_template(
                    &raw,
                    &[
                        ("titulo", stem.clone()),
                        ("fecha", format!("{:04}-{:02}-{:02}", year, month, day)),
                        ("dia", format!("{:02}", day)),
                        ("anio", format!("{:04}", year)),
                        ("mes", format!("{:02}", month)),
                    ],
                )
            }
            None => format!("# {}\n\n", stem),
        };
        match fs::write(&path, content) {
            Ok(()) => {
                self.search_query.clear();
                self.refresh_notes();
                self.load_note(path);
                self.git_backup("nueva nota", false);
            }
            Err(e) => {
                self.status = format!("No se pudo crear la nota: {}", e);
            }
        }
    }

    fn create_daily_note(&mut self) {
        if self.dirty {
            self.save_note();
            if self.dirty {
                return;
            }
        }
        let dir = match self.notes_dir.clone() {
            Some(dir) => dir,
            None => {
                self.status = "Abre una bóveda primero".to_string();
                return;
            }
        };

        let (y, m, d) = today_ymd();
        let name = format!("{:04}-{:02}-{:02}", y, m, d);
        let path = dir.join(format!("{}.md", name));
        if !path.exists() {
            let template = self.templates.iter().find(|template| {
                template
                    .file_stem()
                    .map(|stem| stem.to_string_lossy().to_lowercase().contains("diar"))
                    .unwrap_or(false)
            });
            let content = match template {
                Some(template) => {
                    let raw = fs::read_to_string(template).unwrap_or_default();
                    render_template(
                        &raw,
                        &[
                            ("titulo", name.clone()),
                            ("fecha", name.clone()),
                            ("dia", format!("{:02}", d)),
                            ("anio", format!("{:04}", y)),
                            ("mes", format!("{:02}", m)),
                        ],
                    )
                }
                None => format!(
                    "# {}\n\n## Ideas sueltas\n- \n\n## Conexiones\n- [[]]\n\n## Próximo paso\n- \n",
                    name
                ),
            };
            if let Err(e) = fs::write(&path, content) {
                self.status = format!("No se pudo crear la nota diaria: {}", e);
                return;
            }
        }

        self.search_query.clear();
        self.refresh_notes();
        self.load_note(path);
        self.git_backup("nota diaria", false);
    }

    fn load_note(&mut self, path: PathBuf) {
        if self.dirty {
            self.save_note();
            if self.dirty {
                return;
            }
        }
        match fs::read_to_string(&path) {
            Ok(content) => {
                self.note_content = content;
                self.wiki_cursor = self.note_content.chars().count();
                self.selected_note = Some(path);
                self.dirty = false;
                self.status.clear();
                self.update_links();
                self.refresh_backlinks();
            }
            Err(e) => {
                self.status = format!("No se pudo abrir la nota: {}", e);
            }
        }
    }

    fn open_wiki_target(&mut self, target_name: &str, section: Option<&str>) {
        match self.vault_index.get(target_name).cloned() {
            Some(path) => self.open_path_with_section(path, section),
            None => self.status = format!("No existe la nota «{}»", target_name),
        }
    }

    fn open_path_with_section(&mut self, path: PathBuf, section: Option<&str>) {
        self.load_note(path);
        if let Some(section) = section.filter(|value| !value.is_empty())
            && !self.jump_to_section(section)
        {
            self.status = format!("No se encontró la sección «{}»", section);
        }
    }

    fn jump_to_section(&mut self, section: &str) -> bool {
        let wanted = section.trim().trim_start_matches('#').trim().to_lowercase();
        let mut char_offset = 0usize;
        for line in self.note_content.clone().split_inclusive('\n') {
            let heading = line.trim().trim_start_matches('#').trim();
            if line.trim().starts_with('#')
                && !heading.is_empty()
                && heading.to_lowercase() == wanted
            {
                self.preview_mode = false;
                self.pending_cursor = Some(char_offset);
                self.wiki_cursor = char_offset;
                return true;
            }
            char_offset += line.chars().count();
        }
        false
    }

    fn mark_dirty(&mut self) {
        self.dirty = true;
        self.dirty_since = Some(Instant::now());
    }

    fn save_note(&mut self) {
        if let Some(path) = self.selected_note.clone() {
            match fs::write(&path, &self.note_content) {
                Ok(()) => {
                    self.dirty = false;
                    self.status.clear();
                    self.reindex();
                    self.git_backup("cambios guardados", true);
                }
                Err(e) => {
                    self.status = format!("No se pudo guardar: {}", e);
                }
            }
        }
    }

    fn update_links(&mut self) {
        let content = self.note_content.clone();
        self.update_links_from_content(&content);
    }

    fn update_links_from_content(&mut self, content: &str) {
        let parsed = parse_wiki_links(&self.link_regex, content);
        let outgoing = parsed
            .into_iter()
            .map(|link| NoteLink {
                target: self.vault_index.get(&link.target_name).cloned(),
                target_name: link.target_name,
                label: link.label,
                section: link.section,
            })
            .collect();
        self.outgoing = outgoing;
    }

    fn show_editor(&mut self, ui: &mut egui::Ui) {
        let mut content = std::mem::take(&mut self.note_content);
        let before = content.clone();
        let output = egui::TextEdit::multiline(&mut content)
            .desired_width(ui.available_width())
            .font(egui::TextStyle::Monospace)
            .show(ui);
        if content != before {
            self.mark_dirty();
        }

        let mut focus_editor = false;
        let cursor_index = output
            .cursor_range
            .map(|range| range.primary.ccursor.index)
            .unwrap_or(self.wiki_cursor);
        if output.response.has_focus() {
            self.wiki_cursor = cursor_index;
        }
        if let Some(index) = self.pending_cursor.take() {
            let mut state = output.state.clone();
            state
                .cursor
                .set_char_range(Some(egui::text::CCursorRange::one(
                    egui::text::CCursor::new(index),
                )));
            state.store(ui.ctx(), output.response.id);
            output.response.request_focus();
            self.wiki_cursor = index;
        }
        if let Some((start, query)) = wiki_query_at(&content, cursor_index) {
            let query_lower = query.to_lowercase();
            let candidates: Vec<String> = self
                .notes
                .iter()
                .filter_map(|path| {
                    path.file_stem()
                        .map(|stem| stem.to_string_lossy().into_owned())
                })
                .filter(|name| query_lower.is_empty() || name.to_lowercase().contains(&query_lower))
                .take(8)
                .collect();

            if !candidates.is_empty() {
                let mut chosen = None;
                egui::Frame::group(ui.style()).show(ui, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(egui::RichText::new("Insertar enlace:").small().weak());
                        for name in &candidates {
                            if ui
                                .selectable_label(false, format!("[[{}]]", name))
                                .clicked()
                            {
                                chosen = Some(name.clone());
                            }
                        }
                    });
                });

                if let Some(name) = chosen {
                    let cursor_byte = content
                        .char_indices()
                        .nth(cursor_index)
                        .map(|(index, _)| index)
                        .unwrap_or(content.len());
                    let (updated, new_cursor) =
                        replace_wiki_query(&content, start, cursor_byte, &name);
                    content = updated;
                    self.mark_dirty();
                    self.status = format!("Enlace insertado: {}", name);
                    let mut state = output.state.clone();
                    state
                        .cursor
                        .set_char_range(Some(egui::text::CCursorRange::one(
                            egui::text::CCursor::new(new_cursor),
                        )));
                    state.store(ui.ctx(), output.response.id);
                    focus_editor = true;
                }
            }
        }

        self.note_content = content;
        if self.note_content != before {
            self.update_links();
        }
        if focus_editor {
            output.response.request_focus();
        } else if let Some(pointer) = output.response.hover_pos() {
            self.show_wiki_hover(ui, &output, pointer);
        }
    }

    fn show_wiki_hover(
        &self,
        ui: &egui::Ui,
        output: &egui::text_edit::TextEditOutput,
        pointer: egui::Pos2,
    ) {
        let mut hovered = None;
        for capture in self.link_regex.captures_iter(&self.note_content) {
            let Some(full) = capture.get(0) else { continue };
            let Some(raw) = capture.get(1) else { continue };
            let target_name = raw
                .as_str()
                .split('|')
                .next()
                .unwrap_or("")
                .split('#')
                .next()
                .unwrap_or("")
                .trim()
                .to_string();
            if target_name.is_empty() {
                continue;
            }
            let start_char = self.note_content[..full.start()].chars().count();
            let end_char = self.note_content[..full.end()].chars().count();
            let start_rect = output
                .galley
                .pos_from_ccursor(egui::text::CCursor::new(start_char));
            let end_rect = output
                .galley
                .pos_from_ccursor(egui::text::CCursor::new(end_char));
            let rect = start_rect
                .union(end_rect)
                .translate(output.galley_pos.to_vec2())
                .expand(3.0);
            if rect.contains(pointer) {
                hovered = Some(target_name);
                break;
            }
        }

        let Some(target_name) = hovered else { return };
        let content = self
            .vault_index
            .get(&target_name)
            .and_then(|path| self.note_contents.get(path));
        egui::show_tooltip_at_pointer(
            ui.ctx(),
            egui::Id::new(("wiki_hover", &target_name)),
            |ui| {
                ui.set_max_width(360.0);
                ui.label(egui::RichText::new(&target_name).strong());
                match content {
                    Some(text) => {
                        let excerpt = text
                            .lines()
                            .filter(|line| !line.trim().is_empty())
                            .take(8)
                            .collect::<Vec<_>>()
                            .join("\n");
                        let excerpt: String = excerpt.chars().take(420).collect();
                        ui.label(egui::RichText::new(excerpt).small());
                    }
                    None => {
                        ui.label(
                            egui::RichText::new("No existe la nota todavía.")
                                .small()
                                .color(egui::Color32::from_rgb(230, 120, 120)),
                        );
                    }
                }
            },
        );
    }

    fn build_preview_markdown(&self) -> (String, Vec<(String, String, Option<String>)>) {
        let (_, source) = parse_frontmatter(&self.note_content);
        let mut output = String::new();
        let mut links = Vec::new();
        let mut in_fence = false;

        for line in source.split_inclusive('\n') {
            if line.trim_start().starts_with("```") {
                in_fence = !in_fence;
                output.push_str(line);
                continue;
            }
            if in_fence {
                output.push_str(line);
                continue;
            }

            let mut last = 0;
            for capture in self.link_regex.captures_iter(line) {
                let full = capture.get(0).unwrap();
                let raw = capture.get(1).unwrap().as_str().trim();
                let (before_pipe, alias) = match raw.split_once('|') {
                    Some((target, alias)) => (target, Some(alias)),
                    None => (raw, None),
                };
                let (target, section) = match before_pipe.split_once('#') {
                    Some((target, section)) => (
                        target,
                        Some(section.trim().to_string()).filter(|value| !value.is_empty()),
                    ),
                    None => (before_pipe, None),
                };
                let target_name = target.trim().to_string();

                output.push_str(&line[last..full.start()]);
                if target_name.is_empty() {
                    output.push_str(full.as_str());
                } else {
                    let label = alias
                        .map(str::trim)
                        .filter(|value| !value.is_empty())
                        .unwrap_or(raw)
                        .to_string();
                    let key = format!("wiki:{}", links.len());
                    output.push_str(&format!("[{}]({})", label, key));
                    links.push((key, target_name, section));
                }
                last = full.end();
            }
            output.push_str(&line[last..]);
        }

        (output, links)
    }

    fn show_preview(&mut self, ui: &mut egui::Ui) {
        let fields: Vec<(String, String)> = parse_frontmatter(&self.note_content)
            .0
            .into_iter()
            .map(|(key, value)| (key.to_string(), value.to_string()))
            .collect();
        if !fields.is_empty() {
            ui.horizontal_wrapped(|ui| {
                for (key, value) in &fields {
                    ui.label(
                        egui::RichText::new(format!("{key}: {value}"))
                            .small()
                            .weak(),
                    );
                }
            });
            ui.separator();
        }
        let (markdown, links) = self.build_preview_markdown();
        for (key, _, _) in &links {
            self.commonmark_cache.add_link_hook(key.clone());
        }

        CommonMarkViewer::new("note_viewer").show(ui, &mut self.commonmark_cache, &markdown);

        let clicked = links
            .iter()
            .find(|(key, _, _)| self.commonmark_cache.get_link_hook(key) == Some(true))
            .map(|(_, target, section)| (target.clone(), section.clone()));

        if let Some((target_name, section)) = clicked {
            self.open_wiki_target(&target_name, section.as_deref());
        }
    }

    fn apply_appearance(&self, ctx: &egui::Context) {
        let mut style = (*ctx.style()).clone();
        style.visuals = match self.theme {
            ThemeMode::Dark => egui::Visuals::dark(),
            ThemeMode::Light => egui::Visuals::light(),
        };
        let size = self.ui_font_size;
        style
            .text_styles
            .insert(egui::TextStyle::Body, egui::FontId::proportional(size));
        style
            .text_styles
            .insert(egui::TextStyle::Button, egui::FontId::proportional(size));
        style.text_styles.insert(
            egui::TextStyle::Heading,
            egui::FontId::proportional(size + 7.0),
        );
        style.text_styles.insert(
            egui::TextStyle::Small,
            egui::FontId::proportional((size - 2.0).max(9.0)),
        );
        style
            .text_styles
            .insert(egui::TextStyle::Monospace, egui::FontId::monospace(size));
        style.spacing.item_spacing = egui::vec2(8.0, 6.0);
        style.spacing.button_padding = egui::vec2(10.0, 6.0);
        let rounding = egui::Rounding::same(8.0);
        style.visuals.widgets.noninteractive.rounding = rounding;
        style.visuals.widgets.inactive.rounding = rounding;
        style.visuals.widgets.hovered.rounding = rounding;
        style.visuals.widgets.active.rounding = rounding;
        style.visuals.selection.bg_fill = egui::Color32::from_rgb(110, 96, 190);
        ctx.set_style(style);
    }

    fn load_saved_ai_key(&mut self) {
        match keychain_get() {
            Ok(Some(key)) => self.ai_api_key = key,
            Ok(None) => {}
            Err(err) => self.ai_status = err,
        }
    }

    fn save_ai_key(&mut self) {
        let key = self.ai_api_key.trim().to_string();
        let result = if key.is_empty() {
            keychain_delete().map(|_| "Clave eliminada del Llavero".to_string())
        } else {
            keychain_set(&key).map(|_| "Clave guardada en el Llavero".to_string())
        };
        self.ai_status = match result {
            Ok(message) => message,
            Err(err) => err,
        };
    }

    fn delete_ai_key(&mut self) {
        self.ai_api_key.clear();
        self.ai_status = match keychain_delete() {
            Ok(()) => "Clave eliminada del Llavero".to_string(),
            Err(err) => err,
        };
    }

    fn poll_ai(&mut self) {
        let Some(receiver) = self.ai_rx.take() else {
            return;
        };
        let mut finished = false;
        loop {
            match receiver.try_recv() {
                Ok(Ok(AiMessage::Delta(delta))) => {
                    self.ai_result.push_str(&delta);
                    self.ai_status = "Recibiendo respuesta...".to_string();
                }
                Ok(Ok(AiMessage::Done)) => {
                    let action = self.ai_action;
                    self.ai_suggested_links = if action == AiAction::Suggest {
                        self.extract_ai_suggestions()
                    } else {
                        Vec::new()
                    };
                    self.ai_suggested_tags = if matches!(action, AiAction::Tags | AiAction::Polish)
                    {
                        parse_ai_tags(&self.ai_result)
                    } else {
                        Vec::new()
                    };
                    self.ai_suggested_title =
                        if matches!(action, AiAction::Title | AiAction::Polish) {
                            parse_ai_title(&self.ai_result)
                        } else {
                            None
                        };
                    self.ai_status = match action {
                        AiAction::Tags => {
                            if self.ai_suggested_tags.is_empty() {
                                "La IA no propuso etiquetas".to_string()
                            } else {
                                "Etiquetas propuestas".to_string()
                            }
                        }
                        AiAction::Title => {
                            if self.ai_suggested_title.is_none() {
                                "La IA no propuso un título".to_string()
                            } else {
                                "Título propuesto".to_string()
                            }
                        }
                        AiAction::Polish => "Propuesta lista".to_string(),
                        _ => "Respuesta lista".to_string(),
                    };
                    self.ai_pending = false;
                    finished = true;
                    break;
                }
                Ok(Err(err)) => {
                    self.ai_status = err;
                    self.ai_pending = false;
                    finished = true;
                    break;
                }
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.ai_status = "La consulta se interrumpió".to_string();
                    self.ai_pending = false;
                    finished = true;
                    break;
                }
            }
        }
        if !finished {
            self.ai_rx = Some(receiver);
        }
    }

    fn build_ai_prompt_with(&self, suggest: bool, override_instruction: Option<&str>) -> String {
        let note_name = self
            .selected_note
            .as_ref()
            .and_then(|path| {
                path.strip_prefix(self.notes_dir.as_deref().unwrap_or(Path::new("")))
                    .ok()
            })
            .map(|path| path.display().to_string())
            .unwrap_or_else(|| "(ninguna nota seleccionada)".to_string());

        let content: String = self.note_content.chars().take(12_000).collect();
        let selected_tags = self
            .selected_note
            .as_ref()
            .and_then(|path| self.note_tags.get(path))
            .cloned()
            .unwrap_or_default();

        // Contexto corto y relevante: backlinks, etiquetas compartidas y menciones.
        let mut related: Vec<(usize, PathBuf)> = self
            .notes
            .iter()
            .filter(|path| self.selected_note.as_ref() != Some(*path))
            .filter_map(|path| {
                let mut score = 0usize;
                if self.backlinks.contains(path) {
                    score += 5;
                }
                if let Some(tags) = self.note_tags.get(path) {
                    score += tags
                        .iter()
                        .filter(|tag| selected_tags.contains(tag))
                        .count()
                        * 2;
                }
                if let (Some(stem), Some(text)) = (
                    path.file_stem().and_then(|stem| stem.to_str()),
                    self.note_contents.get(path),
                ) && contains_word(text, stem)
                {
                    score += 1;
                }
                (score > 0).then(|| (score, path.clone()))
            })
            .collect();
        related.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));

        let related_text = related
            .iter()
            .take(5)
            .filter_map(|(_, path)| {
                let relative = path
                    .strip_prefix(self.notes_dir.as_deref().unwrap_or(Path::new("")))
                    .unwrap_or(path)
                    .display()
                    .to_string();
                let text = self.note_contents.get(path)?;
                let excerpt: String = text.chars().take(900).collect();
                let tags = self
                    .note_tags
                    .get(path)
                    .map(|tags| {
                        tags.iter()
                            .map(|tag| format!("#{tag}"))
                            .collect::<Vec<_>>()
                            .join(" ")
                    })
                    .unwrap_or_default();
                Some(format!(
                    "### {}\nEtiquetas: {}\n{}\n",
                    relative, tags, excerpt
                ))
            })
            .collect::<Vec<_>>()
            .join("\n");

        let titles = self
            .notes
            .iter()
            .take(80)
            .filter_map(|path| {
                path.file_stem()
                    .map(|stem| stem.to_string_lossy().to_string())
            })
            .collect::<Vec<_>>()
            .join("\n- ");

        let instruction = if let Some(custom) = override_instruction {
            custom.to_string()
        } else if suggest {
            "Sugiere entre 3 y 5 conexiones concretas con otras notas de la bóveda. \
             Para cada una usa exactamente el formato [[Nombre exacto de la nota]] y añade una razón breve. \
             Usa solo nombres que existan en la lista de notas. Si ninguna encaja, dilo."
                .to_string()
        } else if self.ai_question.trim().is_empty() {
            "Ayúdame a ordenar las ideas de esta nota y propone un próximo paso.".to_string()
        } else {
            self.ai_question.trim().to_string()
        };

        format!(
            "Eres un asistente para preparar prédicas. Responde en español, con claridad y sin inventar citas bíblicas.\n\n\
             Nota actual: {}\n\nContenido:\n{}\n\nContexto relacionado:\n{}\n\nNotas disponibles:\n- {}\n\nInstrucción:\n{}",
            note_name, content, related_text, titles, instruction
        )
    }

    fn extract_ai_suggestions(&self) -> Vec<String> {
        let mut names: Vec<String> = Vec::new();
        for capture in self.link_regex.captures_iter(&self.ai_result) {
            let Some(raw) = capture.get(1) else { continue };
            let target = raw
                .as_str()
                .split('|')
                .next()
                .unwrap_or("")
                .split('#')
                .next()
                .unwrap_or("")
                .trim();
            if self.vault_index.contains_key(target) && !names.iter().any(|name| name == target) {
                names.push(target.to_string());
            }
        }
        names
    }

    fn insert_wiki_link(&mut self, name: &str) {
        if self.selected_note.is_none() {
            self.ai_status = "Selecciona una nota antes de insertar un enlace".to_string();
            return;
        }
        let cursor = self.wiki_cursor.min(self.note_content.chars().count());
        let byte = self
            .note_content
            .char_indices()
            .nth(cursor)
            .map(|(index, _)| index)
            .unwrap_or(self.note_content.len());
        let mut insertion = format!("[[{}]]", name);
        if self.note_content[..byte]
            .chars()
            .last()
            .is_some_and(|c| !c.is_whitespace())
        {
            insertion.insert(0, ' ');
        }
        if self.note_content[byte..]
            .chars()
            .next()
            .is_some_and(|c| !c.is_whitespace())
        {
            insertion.push(' ');
        }
        self.note_content.insert_str(byte, &insertion);
        self.wiki_cursor = cursor + insertion.chars().count();
        self.mark_dirty();
        self.update_links();
        self.status = format!("Enlace insertado: {}", name);
        self.ai_status = format!("Insertado [[{}]]", name);
    }

    fn save_ai_as_note(&mut self) {
        let result = self.ai_result.trim().to_string();
        if result.is_empty() {
            return;
        }
        if self.dirty {
            self.save_note();
            if self.dirty {
                self.ai_status = "No se pudo guardar la nota actual".to_string();
                return;
            }
        }
        let dir = match self.notes_dir.clone() {
            Some(dir) => dir,
            None => {
                self.ai_status = "Abre una bóveda primero".to_string();
                return;
            }
        };
        let first_line = result
            .lines()
            .find(|line| !line.trim().is_empty())
            .unwrap_or("Sugerencia IA")
            .trim()
            .trim_start_matches(|c: char| c == '#' || c == '-' || c == '*' || c.is_whitespace());
        let base = if first_line.is_empty() {
            timestamp_slug()
        } else {
            sanitize_note_name(&first_line.chars().take(60).collect::<String>())
        };
        let mut path = dir.join(format!("{base}.md"));
        let mut counter = 1;
        while path.exists() {
            path = dir.join(format!("{base}-{counter}.md"));
            counter += 1;
        }
        let title = path
            .file_stem()
            .map(|stem| stem.to_string_lossy().to_string())
            .unwrap_or_else(|| base.clone());
        match fs::write(&path, format!("# {title}\n\n{result}\n")) {
            Ok(()) => {
                self.refresh_notes();
                self.load_note(path);
                self.ai_status = "Respuesta guardada como nota".to_string();
            }
            Err(err) => self.ai_status = format!("No se pudo guardar la nota: {err}"),
        }
    }

    fn append_ai_to_note(&mut self) {
        let result = self.ai_result.trim().to_string();
        if result.is_empty() || self.selected_note.is_none() {
            self.ai_status = "Selecciona una nota primero".to_string();
            return;
        }
        self.note_content
            .push_str(&format!("\n\n## Sugerencia IA\n\n{result}\n"));
        self.mark_dirty();
        self.save_note();
        self.ai_status = if self.dirty {
            "No se pudo guardar la sugerencia".to_string()
        } else {
            "Sugerencia añadida a la nota".to_string()
        };
    }

    fn ask_ai(&mut self, suggest: bool) {
        let action = if suggest {
            AiAction::Suggest
        } else {
            AiAction::Chat
        };
        self.start_ai_request(suggest, action, None);
    }

    fn ask_ai_action(&mut self, action: AiAction) {
        if self.selected_note.is_none() {
            self.ai_status = "Selecciona una nota primero".to_string();
            return;
        }
        let instruction = match action {
            AiAction::Tags => {
                "Propón de 3 a 6 etiquetas breves para esta nota. Responde SOLO una línea con este formato exacto: ETIQUETAS: #fe #gracia #oracion. Sin explicaciones."
            }
            AiAction::Title => {
                "Propón un título breve y claro, máximo 60 caracteres. Responde SOLO una línea con este formato exacto: TÍTULO: Nuevo título. Sin comillas ni explicaciones."
            }
            AiAction::Polish => {
                "Revisa esta nota y propón un título mejor y etiquetas útiles. Responde SOLO dos líneas: TÍTULO: ... y ETIQUETAS: #tag1 #tag2 #tag3. Sin explicaciones."
            }
            _ => return,
        };
        self.start_ai_request(false, action, Some(instruction));
    }

    fn start_ai_request(
        &mut self,
        suggest: bool,
        action: AiAction,
        override_instruction: Option<&str>,
    ) {
        if self.ai_pending {
            return;
        }
        let key = self.ai_api_key.trim().to_string();
        if key.is_empty() {
            self.ai_status = "Falta la API Key de OmniRoute".to_string();
            return;
        }

        let base_url = self.ai_base_url.trim().to_string();
        let model = self.ai_model.trim().to_string();
        let prompt = self.build_ai_prompt_with(suggest, override_instruction);
        let (sender, receiver) = mpsc::channel();

        self.ai_pending = true;
        self.ai_action = action;
        self.ai_rx = Some(receiver);
        self.ai_result.clear();
        self.ai_suggested_links.clear();
        self.ai_suggested_tags.clear();
        self.ai_suggested_title = None;
        self.ai_status = "Consultando OmniRoute...".to_string();

        std::thread::spawn(move || {
            let stream_sender = sender.clone();
            let result = stream_ai(&base_url, &key, &model, &prompt, |delta| {
                let _ = stream_sender.send(Ok(AiMessage::Delta(delta.to_string())));
            });
            let _ = match result {
                Ok(()) => sender.send(Ok(AiMessage::Done)),
                Err(err) => sender.send(Err(err)),
            };
        });
    }

    fn apply_ai_tags(&mut self) {
        if self.ai_suggested_tags.is_empty() {
            self.ai_status = "No hay etiquetas para aplicar".to_string();
            return;
        }
        let Some(path) = self.selected_note.clone() else {
            self.ai_status = "Selecciona una nota primero".to_string();
            return;
        };
        if self.dirty {
            self.save_note();
            if self.dirty {
                self.ai_status = "No se pudo guardar la nota actual".to_string();
                return;
            }
        }
        let content = fs::read_to_string(&path).unwrap_or_else(|_| self.note_content.clone());
        let updated = apply_tags(&content, &self.ai_suggested_tags);
        match fs::write(&path, &updated) {
            Ok(()) => {
                self.note_content = updated;
                self.refresh_notes();
                self.load_note(path);
                self.status = "Etiquetas aplicadas".to_string();
                self.ai_status = self.status.clone();
                self.git_backup("etiquetas aplicadas", false);
            }
            Err(err) => self.ai_status = format!("No se pudieron aplicar etiquetas: {err}"),
        }
    }

    fn apply_ai_title(&mut self) {
        let Some(title) = self.ai_suggested_title.clone() else {
            self.ai_status = "No hay título para aplicar".to_string();
            return;
        };
        let Some(old) = self.selected_note.clone() else {
            self.ai_status = "Selecciona una nota primero".to_string();
            return;
        };
        self.rename_note(&old, &title);
        self.ai_status = self.status.clone();
    }

    fn stop_ai(&mut self) {
        self.ai_rx = None;
        self.ai_pending = false;
        self.ai_status = "Consulta detenida".to_string();
    }

    fn show_ai_dock(&mut self, ctx: &egui::Context) {
        if self.screenshot_mode {
            return;
        }
        let label = if self.ai_visible { "✕ IA" } else { "✨ IA" };
        egui::Area::new(egui::Id::new("ai_dock"))
            .anchor(egui::Align2::RIGHT_BOTTOM, egui::vec2(-18.0, -18.0))
            .show(ctx, |ui| {
                let button = egui::Button::new(egui::RichText::new(label).strong());
                if ui.add(button).clicked() {
                    self.ai_visible = !self.ai_visible;
                }
            });
    }

    fn show_ai_window(&mut self, ctx: &egui::Context) {
        if !self.ai_visible {
            return;
        }
        let mut open = true;
        egui::Window::new("Asistente IA")
            .open(&mut open)
            .resizable(true)
            .collapsible(true)
            .vscroll(true)
            .default_width(360.0)
            .default_height(430.0)
            .min_width(280.0)
            .default_pos(ctx.screen_rect().right_top() + egui::vec2(-390.0, 50.0))
            .show(ctx, |ui| self.show_ai_panel(ui));
        if !open {
            self.ai_visible = false;
        }
    }

    fn show_ai_config(&mut self, ui: &mut egui::Ui) {
        ui.label(
            egui::RichText::new("OmniRoute / API compatible con OpenAI")
                .small()
                .weak(),
        );
        ui.separator();

        ui.label("API Key");
        ui.add(
            egui::TextEdit::singleline(&mut self.ai_api_key)
                .password(true)
                .desired_width(ui.available_width())
                .hint_text("sk-..."),
        );
        ui.horizontal_wrapped(|ui| {
            if ui.button("Guardar en Llavero").clicked() {
                self.save_ai_key();
            }
            if ui.button("Borrar del Llavero").clicked() {
                self.delete_ai_key();
            }
            if !self.ai_pending && ui.button("Probar").clicked() {
                self.ask_ai(false);
            }
        });

        ui.add_space(6.0);
        ui.label("Base URL");
        ui.add(
            egui::TextEdit::singleline(&mut self.ai_base_url).desired_width(ui.available_width()),
        );
        ui.label("Modelo");
        ui.add(egui::TextEdit::singleline(&mut self.ai_model).desired_width(ui.available_width()));
    }

    fn show_settings(&mut self, ui: &mut egui::Ui) {
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.heading("Ajustes");
                ui.separator();

                ui.label(egui::RichText::new("Apariencia").strong());
                ui.label("Tema");
                ui.horizontal(|ui| {
                    ui.selectable_value(&mut self.theme, ThemeMode::Dark, "Oscuro");
                    ui.selectable_value(&mut self.theme, ThemeMode::Light, "Claro");
                });
                ui.add_space(6.0);
                ui.label("Tamaño de letra");
                ui.add(egui::Slider::new(&mut self.ui_font_size, 10.0..=22.0).step_by(1.0));
                ui.label(
                    egui::RichText::new(
                        "Este texto cambia al instante para que pruebes el tamaño.",
                    )
                    .small(),
                );

                ui.separator();
                ui.label(egui::RichText::new("Asistente IA").strong());
                self.show_ai_config(ui);
                ui.separator();
                self.show_git_settings(ui);
                ui.separator();
                ui.label(
                    egui::RichText::new(
                        "Los ajustes de tema y tamaño se guardan al cerrar la app.",
                    )
                    .small()
                    .weak(),
                );
            });
    }

    fn show_git_settings(&mut self, ui: &mut egui::Ui) {
        ui.label(egui::RichText::new("Backup Git").strong());
        if !git::git_available() {
            ui.label(egui::RichText::new("Git no está instalado").small().weak());
            return;
        }
        ui.checkbox(&mut self.git_enabled, "Guardar cambios automáticamente");
        ui.horizontal(|ui| {
            ui.label("Intervalo (minutos)");
            ui.add(egui::DragValue::new(&mut self.git_interval_minutes).clamp_range(1..=1440));
        });
        let repo = self.notes_dir.as_ref().is_some_and(|dir| git::is_repo(dir));
        ui.horizontal_wrapped(|ui| {
            if !repo && ui.button("Iniciar repositorio").clicked() {
                self.git_init_now();
            }
            if repo && ui.button("Guardar ahora").clicked() {
                self.git_commit_now();
            }
            if repo && ui.button("Ver historial").clicked() {
                self.git_history_open = true;
                self.refresh_git_history();
            }
            if ui.button("Sincronizar desde VPS").clicked() {
                self.sync_from_server();
            }
        });
        if self.sync_pending {
            ui.label(egui::RichText::new("Sincronizando…").small().weak());
        }
        ui.label(
            egui::RichText::new(format!("Cambios sin confirmar: {}", self.git_pending))
                .small()
                .weak(),
        );
        if !self.git_status.is_empty() {
            ui.label(egui::RichText::new(&self.git_status).small());
        }
        ui.label(
            egui::RichText::new("La historia se guarda en .git dentro de la bóveda.")
                .small()
                .weak(),
        );
    }

    fn show_git_history(&mut self, ctx: &egui::Context) {
        if !self.git_history_open {
            return;
        }
        let mut open = true;
        egui::Window::new("Historial de backups")
            .open(&mut open)
            .default_size(egui::vec2(560.0, 440.0))
            .show(ctx, |ui| {
                egui::ScrollArea::vertical().show(ui, |ui| {
                    if self.git_history.is_empty() {
                        ui.label("Todavía no hay backups.");
                        return;
                    }
                    let dir = self.notes_dir.clone();
                    let mut restore: Option<(String, String)> = None;
                    for commit in self.git_history.clone() {
                        ui.separator();
                        ui.horizontal(|ui| {
                            ui.label(egui::RichText::new(&commit.hash).monospace().small());
                            ui.label(egui::RichText::new(&commit.date).small().weak());
                        });
                        ui.label(&commit.message);
                        for file in &commit.files {
                            ui.horizontal(|ui| {
                                ui.label(egui::RichText::new(file).small().weak());
                                if ui.small_button("Restaurar").clicked() {
                                    restore = Some((commit.hash.clone(), file.clone()));
                                }
                            });
                        }
                    }
                    if let Some((hash, file)) = restore
                        && let Some(dir) = dir
                    {
                        match git::restore_to_note(&dir, &hash, &file) {
                            Ok(path) => {
                                let name = path
                                    .file_name()
                                    .map(|n| n.to_string_lossy().to_string())
                                    .unwrap_or_default();
                                self.status = format!("Versión restaurada como {name}");
                                self.refresh_notes();
                            }
                            Err(e) => self.status = format!("No se pudo restaurar: {e}"),
                        }
                    }
                });
            });
        if !open {
            self.git_history_open = false;
        }
    }

    fn show_ai_panel(&mut self, ui: &mut egui::Ui) {
        self.show_ai_config(ui);
        ui.separator();
        ui.label("Pregunta o instrucción (opcional)");
        ui.add(
            egui::TextEdit::multiline(&mut self.ai_question)
                .desired_rows(2)
                .desired_width(ui.available_width())
                .hint_text("Ej: dame un bosquejo o conecta esta idea con otra nota"),
        );

        ui.horizontal(|ui| {
            if ui
                .add_enabled(!self.ai_pending, egui::Button::new("Sugerir conexiones"))
                .clicked()
            {
                self.ask_ai(true);
            }
            if ui
                .add_enabled(!self.ai_pending, egui::Button::new("Preguntar"))
                .clicked()
            {
                self.ask_ai(false);
            }
            if self.ai_pending && ui.button("Detener").clicked() {
                self.stop_ai();
            }
        });
        ui.horizontal_wrapped(|ui| {
            if ui
                .add_enabled(!self.ai_pending, egui::Button::new("🛠 Mejorar nota"))
                .clicked()
            {
                self.ask_ai_action(AiAction::Polish);
            }
            if ui
                .add_enabled(!self.ai_pending, egui::Button::new("🏷 Etiquetas"))
                .clicked()
            {
                self.ask_ai_action(AiAction::Tags);
            }
            if ui
                .add_enabled(!self.ai_pending, egui::Button::new("✎ Título"))
                .clicked()
            {
                self.ask_ai_action(AiAction::Title);
            }
        });

        if !self.ai_status.is_empty() {
            let color = if self.ai_pending {
                egui::Color32::from_rgb(220, 190, 110)
            } else if self.ai_result.is_empty() {
                egui::Color32::from_rgb(230, 120, 120)
            } else {
                egui::Color32::from_gray(170)
            };
            ui.label(egui::RichText::new(&self.ai_status).small().color(color));
        }

        ui.separator();
        let result = self.ai_result.clone();
        let suggestions = self.ai_suggested_links.clone();
        let suggested_tags = self.ai_suggested_tags.clone();
        let suggested_title = self.ai_suggested_title.clone();
        let mut save_note_clicked = false;
        let mut append_clicked = false;
        let mut insert_choice: Option<String> = None;
        let mut apply_tags_clicked = false;
        let mut apply_title_clicked = false;

        egui::ScrollArea::vertical()
            .max_height(280.0)
            .show(ui, |ui| {
                if result.is_empty() {
                    ui.label(
                        egui::RichText::new(
                            "Configura la clave y pide una sugerencia. La respuesta aparecerá aquí.",
                        )
                        .weak(),
                    );
                } else {
                    CommonMarkViewer::new("ai_result_viewer").show(
                        ui,
                        &mut self.commonmark_cache,
                        &result,
                    );
                    ui.add_space(6.0);
                    ui.horizontal_wrapped(|ui| {
                        if ui.button("Guardar como nota").clicked() {
                            save_note_clicked = true;
                        }
                        if ui.button("Añadir a la nota").clicked() {
                            append_clicked = true;
                        }
                    });
                }

                if !suggestions.is_empty() {
                    ui.add_space(8.0);
                    egui::Frame::group(ui.style()).show(ui, |ui| {
                        ui.label(
                            egui::RichText::new("Enlaces sugeridos")
                                .small()
                                .strong(),
                        );
                        ui.horizontal_wrapped(|ui| {
                            for name in &suggestions {
                                if ui
                                    .selectable_label(false, format!("+ [[{}]]", name))
                                    .clicked()
                                {
                                    insert_choice = Some(name.clone());
                                }
                            }
                        });
                    });
                }

                if !suggested_tags.is_empty() || suggested_title.is_some() {
                    ui.add_space(8.0);
                    egui::Frame::group(ui.style()).show(ui, |ui| {
                        ui.label(
                            egui::RichText::new("Correcciones propuestas")
                                .small()
                                .strong(),
                        );
                        if let Some(title) = &suggested_title {
                            ui.label(format!("Título: {title}"));
                        }
                        if !suggested_tags.is_empty() {
                            ui.label(format!(
                                "Etiquetas: {}",
                                suggested_tags
                                    .iter()
                                    .map(|tag| format!("#{tag}"))
                                    .collect::<Vec<_>>()
                                    .join(" ")
                            ));
                        }
                        ui.horizontal_wrapped(|ui| {
                            if !suggested_tags.is_empty() && ui.button("Aplicar etiquetas").clicked() {
                                apply_tags_clicked = true;
                            }
                            if suggested_title.is_some() && ui.button("Aplicar título").clicked() {
                                apply_title_clicked = true;
                            }
                        });
                    });
                }
            });

        if save_note_clicked {
            self.save_ai_as_note();
        }
        if append_clicked {
            self.append_ai_to_note();
        }
        if let Some(name) = insert_choice {
            self.insert_wiki_link(&name);
        }
        if apply_tags_clicked {
            self.apply_ai_tags();
        }
        if apply_title_clicked {
            self.apply_ai_title();
        }
    }

    fn create_folder(&mut self, name: &str) {
        if name.trim().is_empty() {
            self.status = "Escribe un nombre de carpeta".to_string();
            return;
        }
        let dir = match self.notes_dir.clone() {
            Some(dir) => dir,
            None => {
                self.status = "Abre una bóveda primero".to_string();
                return;
            }
        };
        let folder = sanitize_note_name(name);
        let path = dir.join(&folder);
        match fs::create_dir_all(&path) {
            Ok(()) => {
                self.new_folder_name.clear();
                self.refresh_notes();
                self.status = format!("Carpeta creada: {folder}");
            }
            Err(e) => self.status = format!("No se pudo crear la carpeta: {e}"),
        }
    }

    fn rename_note(&mut self, old: &Path, new_name: &str) {
        if new_name.trim().is_empty() {
            self.status = "Escribe un nombre nuevo".to_string();
            return;
        }
        if self.selected_note.as_deref() == Some(old) && self.dirty {
            self.save_note();
            if self.dirty {
                return;
            }
        }
        let parent = old.parent().unwrap_or_else(|| Path::new(""));
        let new_path = parent.join(format!("{}.md", sanitize_note_name(new_name)));
        if new_path == old {
            self.status = "El nombre no cambió".to_string();
            return;
        }
        if new_path.exists() {
            self.status = "Ya existe una nota con ese nombre".to_string();
            return;
        }
        let was_selected = self.selected_note.as_deref() == Some(old);
        let old_stem = old
            .file_stem()
            .and_then(|stem| stem.to_str())
            .unwrap_or("")
            .to_string();
        let new_stem = new_path
            .file_stem()
            .and_then(|stem| stem.to_str())
            .unwrap_or("")
            .to_string();
        match fs::rename(old, &new_path) {
            Ok(()) => {
                self.refresh_notes();
                let mut updated_links = 0usize;
                for path in self.notes.clone() {
                    if let Ok(content) = fs::read_to_string(&path) {
                        let (updated, count) =
                            rename_wiki_links(&self.link_regex, &content, &old_stem, &new_stem);
                        if count > 0 && fs::write(&path, updated).is_ok() {
                            updated_links += count;
                        }
                    }
                }
                self.refresh_notes();
                if was_selected {
                    self.load_note(new_path);
                }
                self.status = if updated_links > 0 {
                    format!("Nota renombrada; {updated_links} enlaces actualizados")
                } else {
                    "Nota renombrada".to_string()
                };
                self.git_backup("nota renombrada", false);
            }
            Err(e) => self.status = format!("No se pudo renombrar: {e}"),
        }
    }

    fn delete_note(&mut self, path: &Path) {
        match fs::remove_file(path) {
            Ok(()) => {
                self.refresh_notes();
                self.status = "Nota eliminada".to_string();
                self.git_backup("nota eliminada", false);
            }
            Err(e) => self.status = format!("No se pudo eliminar: {e}"),
        }
    }

    fn save_quick_capture(&mut self) {
        let text = self.quick_capture_text.trim().to_string();
        if text.is_empty() {
            self.status = "La captura está vacía".to_string();
            return;
        }
        if self.dirty {
            self.save_note();
            if self.dirty {
                return;
            }
        }
        let dir = match self.notes_dir.clone() {
            Some(dir) => dir,
            None => {
                self.status = "Abre una bóveda primero".to_string();
                return;
            }
        };
        let mut lines = text.lines();
        let first_line = lines
            .next()
            .unwrap_or("Captura")
            .trim()
            .trim_start_matches('#')
            .trim();
        let body = lines.collect::<Vec<_>>().join("\n").trim().to_string();
        let base = if first_line.is_empty() {
            timestamp_slug()
        } else {
            sanitize_note_name(first_line)
        };
        let mut path = dir.join(format!("{base}.md"));
        let mut counter = 1;
        while path.exists() {
            path = dir.join(format!("{base}-{counter}.md"));
            counter += 1;
        }
        let title = path
            .file_stem()
            .map(|stem| stem.to_string_lossy().to_string())
            .unwrap_or_else(|| base.clone());
        let content = if body.is_empty() {
            format!("# {title}\n")
        } else {
            format!("# {title}\n\n{body}\n")
        };
        match fs::write(&path, content) {
            Ok(()) => {
                self.quick_capture_open = false;
                self.quick_capture_focus = false;
                self.quick_capture_text.clear();
                self.refresh_notes();
                self.load_note(path);
                self.status = "Captura guardada".to_string();
            }
            Err(e) => self.status = format!("No se pudo guardar la captura: {e}"),
        }
    }

    fn show_command_palette(&mut self, ctx: &egui::Context) {
        if !self.command_palette_open {
            return;
        }
        let mut open = true;
        let mut action: Option<String> = None;
        egui::Window::new("Paleta de comandos")
            .open(&mut open)
            .resizable(false)
            .default_width(440.0)
            .default_height(420.0)
            .show(ctx, |ui| {
                let response = ui.add(
                    egui::TextEdit::singleline(&mut self.command_query)
                        .hint_text("Buscar comando..."),
                );
                if self.command_focus {
                    response.request_focus();
                    self.command_focus = false;
                }
                ui.separator();
                let query = self.command_query.trim().to_lowercase();
                let commands = [
                    ("Nueva nota", "new_note"),
                    ("Nota diaria", "daily"),
                    ("Captura rápida", "capture"),
                    ("Abrir grafo", "graph"),
                    ("Vista previa", "preview"),
                    ("Guardar nota", "save"),
                    ("Archivos", "files"),
                    ("Conexiones", "connections"),
                    ("Ajustes", "settings"),
                    ("Asistente IA", "ai"),
                    ("Renombrar nota", "rename"),
                    ("Eliminar nota", "delete"),
                    ("Guardar backup Git", "git_commit"),
                    ("Ver historial Git", "git_history"),
                    ("Traer notas del VPS", "sync"),
                    ("Enviar notas al VPS", "sync_up"),
                    ("Abrir bóveda", "vault"),
                ];
                egui::ScrollArea::vertical()
                    .max_height(320.0)
                    .show(ui, |ui| {
                        for (label, id) in commands {
                            if !query.is_empty() && !label.to_lowercase().contains(&query) {
                                continue;
                            }
                            if ui.button(label).clicked() {
                                action = Some(id.to_string());
                            }
                        }
                    });
            });
        if !open {
            self.command_palette_open = false;
        }
        let Some(action) = action else {
            return;
        };
        self.command_palette_open = false;
        match action.as_str() {
            "new_note" => self.create_note(None),
            "daily" => self.create_daily_note(),
            "capture" => {
                self.quick_capture_open = true;
                self.quick_capture_focus = true;
            }
            "graph" => {
                self.show_graph_view = true;
                self.graph_needs_fit = true;
            }
            "preview" => self.preview_mode = !self.preview_mode,
            "save" => self.save_note(),
            "files" => self.panel_mode = PanelMode::Explorer,
            "connections" => self.panel_mode = PanelMode::Connections,
            "settings" => self.panel_mode = PanelMode::Settings,
            "ai" => self.ai_visible = true,
            "git_commit" => self.git_commit_now(),
            "sync" => self.sync_from_server(),
            "sync_up" => self.sync_to_server(),
            "git_history" => {
                self.git_history_open = true;
                self.refresh_git_history();
            }
            "rename" => {
                if let Some(path) = self.selected_note.clone() {
                    self.rename_name = path
                        .file_stem()
                        .and_then(|stem| stem.to_str())
                        .unwrap_or("")
                        .to_string();
                    self.rename_target = Some(path);
                } else {
                    self.status = "Selecciona una nota para renombrar".to_string();
                }
            }
            "delete" => {
                self.delete_target = self.selected_note.clone();
                if self.delete_target.is_none() {
                    self.status = "Selecciona una nota para eliminar".to_string();
                }
            }
            "vault" => {
                if let Some(path) = rfd::FileDialog::new().pick_folder() {
                    self.notes_dir = Some(path);
                    self.refresh_notes();
                }
            }
            _ => {}
        }
    }

    fn show_quick_capture(&mut self, ctx: &egui::Context) {
        if !self.quick_capture_open {
            return;
        }
        let mut open = true;
        egui::Window::new("Captura rápida")
            .open(&mut open)
            .collapsible(false)
            .resizable(true)
            .default_width(560.0)
            .show(ctx, |ui| {
                ui.label("Idea, versículo o frase. Se guarda como nota nueva.");
                let editor = ui.add(
                    egui::TextEdit::multiline(&mut self.quick_capture_text)
                        .desired_rows(7)
                        .desired_width(ui.available_width())
                        .hint_text("Escribe aquí..."),
                );
                if self.quick_capture_focus {
                    editor.request_focus();
                    self.quick_capture_focus = false;
                }
                let save_with_enter =
                    egui::KeyboardShortcut::new(egui::Modifiers::COMMAND, egui::Key::Enter);
                if ui.input_mut(|i| i.consume_shortcut(&save_with_enter)) {
                    self.save_quick_capture();
                }
                ui.horizontal(|ui| {
                    if ui.button("Guardar").clicked() {
                        self.save_quick_capture();
                    }
                    if ui.button("Cancelar").clicked() {
                        self.quick_capture_open = false;
                        self.quick_capture_focus = false;
                        self.quick_capture_text.clear();
                    }
                });
            });
        if !open {
            self.quick_capture_open = false;
            self.quick_capture_focus = false;
            self.quick_capture_text.clear();
        }
    }

    fn show_note_dialogs(&mut self, ctx: &egui::Context) {
        if let Some(target) = self.rename_target.clone() {
            let mut open = true;
            let mut name = self.rename_name.clone();
            egui::Window::new("Renombrar nota")
                .open(&mut open)
                .collapsible(false)
                .show(ctx, |ui| {
                    ui.text_edit_singleline(&mut name);
                    ui.horizontal(|ui| {
                        if ui.button("Renombrar").clicked() {
                            self.rename_note(&target, &name);
                            self.rename_target = None;
                        }
                        if ui.button("Cancelar").clicked() {
                            self.rename_target = None;
                        }
                    });
                });
            if self.rename_target.is_some() {
                self.rename_name = name;
            }
            if !open {
                self.rename_target = None;
            }
        }
        if let Some(target) = self.delete_target.clone() {
            let mut open = true;
            egui::Window::new("Eliminar nota")
                .open(&mut open)
                .collapsible(false)
                .show(ctx, |ui| {
                    let name = target
                        .file_stem()
                        .map(|stem| stem.to_string_lossy().to_string())
                        .unwrap_or_default();
                    ui.label(format!("¿Eliminar «{name}»?"));
                    ui.label("Esta acción no se puede deshacer.");
                    ui.horizontal(|ui| {
                        if ui.button("Eliminar").clicked() {
                            self.delete_note(&target);
                            self.delete_target = None;
                        }
                        if ui.button("Cancelar").clicked() {
                            self.delete_target = None;
                        }
                    });
                });
            if !open {
                self.delete_target = None;
            }
        }
    }

    fn show_explorer(&mut self, ui: &mut egui::Ui) {
        let query = self.search_query.trim().to_lowercase();
        let tag_filter = self.tag_filter.clone();
        let mut all_tags: Vec<String> = self.note_tags.values().flatten().cloned().collect();
        all_tags.sort();
        all_tags.dedup();
        if !all_tags.is_empty() {
            ui.horizontal_wrapped(|ui| {
                if ui
                    .selectable_label(self.tag_filter.is_none(), "Todos")
                    .clicked()
                {
                    self.tag_filter = None;
                }
                for tag in &all_tags {
                    let selected = self.tag_filter.as_deref() == Some(tag.as_str());
                    if ui.selectable_label(selected, format!("#{tag}")).clicked() {
                        self.tag_filter = Some(tag.clone());
                    }
                }
            });
            ui.separator();
        }

        let matches: Vec<PathBuf> = self
            .notes
            .iter()
            .filter(|note| {
                if let Some(tag) = &tag_filter
                    && !self
                        .note_tags
                        .get(*note)
                        .map(|tags| tags.contains(tag))
                        .unwrap_or(false)
                {
                    return false;
                }
                if query.is_empty() {
                    return true;
                }
                let name = note
                    .file_name()
                    .map(|n| n.to_string_lossy().to_lowercase())
                    .unwrap_or_default();
                let content = self
                    .note_contents
                    .get(*note)
                    .map(|c| c.to_lowercase())
                    .unwrap_or_default();
                name.contains(&query) || content.contains(&query)
            })
            .cloned()
            .collect();
        ui.label(format!("{} notas", matches.len()));
        let root = self.notes_dir.clone().unwrap_or_default();
        let mut groups: BTreeMap<String, Vec<PathBuf>> = BTreeMap::new();
        for note in matches {
            let relative = note.strip_prefix(&root).unwrap_or(&note);
            let folder = relative
                .parent()
                .filter(|parent| !parent.as_os_str().is_empty())
                .map(|parent| parent.display().to_string())
                .unwrap_or_default();
            groups.entry(folder).or_default().push(note);
        }
        let mut clicked_note = None;
        egui::ScrollArea::vertical().show(ui, |ui| {
            for (folder, notes) in &groups {
                let title = if folder.is_empty() {
                    "Raíz".to_string()
                } else {
                    folder.clone()
                };
                egui::CollapsingHeader::new(format!("📁 {}", title))
                    .default_open(true)
                    .show(ui, |ui| {
                        for note in notes {
                            let name = note
                                .file_name()
                                .map(|name| name.to_string_lossy())
                                .unwrap_or_default();
                            let tags = self.note_tags.get(note).cloned().unwrap_or_default();
                            let label = if tags.is_empty() {
                                format!("📄 {}", name)
                            } else {
                                format!(
                                    "📄 {}  {}",
                                    name,
                                    tags.iter()
                                        .map(|t| format!("#{t}"))
                                        .collect::<Vec<_>>()
                                        .join(" ")
                                )
                            };
                            let is_selected = self.selected_note.as_ref() == Some(note);
                            let response = ui.selectable_label(is_selected, label);
                            if response.clicked() {
                                clicked_note = Some(note.clone());
                            }
                            response.context_menu(|ui| {
                                if ui.button("Renombrar").clicked() {
                                    self.rename_target = Some(note.clone());
                                    self.rename_name = note
                                        .file_stem()
                                        .map(|stem| stem.to_string_lossy().to_string())
                                        .unwrap_or_default();
                                    ui.close_menu();
                                }
                                if ui.button("Eliminar").clicked() {
                                    self.delete_target = Some(note.clone());
                                    ui.close_menu();
                                }
                            });
                        }
                    });
            }
        });
        if let Some(note) = clicked_note {
            self.load_note(note);
        }
    }

    fn show_connections(&mut self, ui: &mut egui::Ui) {
        if self.selected_note.is_none() {
            ui.label("Selecciona una nota para ver sus conexiones");
            return;
        }

        let unlinked = self.unlinked_mentions();
        let mut action: Option<NoteLink> = None;
        egui::ScrollArea::vertical().show(ui, |ui| {
            ui.label(
                egui::RichText::new(format!("Enlaces salientes ({})", self.outgoing.len()))
                    .strong(),
            );
            ui.separator();

            if self.outgoing.is_empty() {
                ui.label(egui::RichText::new("Esta nota no enlaza a otras.").weak());
            } else {
                for link in self.outgoing.clone() {
                    let text = if link.target.is_some() {
                        format!("-> {}", link.label)
                    } else {
                        format!("-> {} - sin nota", link.label)
                    };
                    let color = if link.target.is_some() {
                        egui::Color32::from_rgb(130, 190, 240)
                    } else {
                        egui::Color32::from_rgb(230, 120, 120)
                    };
                    let response = ui.add(
                        egui::Label::new(egui::RichText::new(text).color(color))
                            .sense(egui::Sense::click()),
                    );
                    let preview = link
                        .target
                        .as_ref()
                        .and_then(|path| self.note_contents.get(path))
                        .map(|content| {
                            content
                                .lines()
                                .filter(|line| !line.trim().is_empty())
                                .take(6)
                                .collect::<Vec<_>>()
                                .join("\n")
                                .chars()
                                .take(320)
                                .collect::<String>()
                        });
                    let response = if let Some(preview) = preview {
                        response.on_hover_ui(|ui| {
                            ui.set_max_width(340.0);
                            ui.label(egui::RichText::new(&link.target_name).strong());
                            ui.label(egui::RichText::new(preview).small());
                        })
                    } else {
                        response
                    };
                    if response.clicked() {
                        action = Some(link);
                    }
                }
            }

            ui.add_space(14.0);
            ui.label(egui::RichText::new(format!("Backlinks ({})", self.backlinks.len())).strong());
            ui.separator();

            if self.backlinks.is_empty() {
                ui.label(egui::RichText::new("Ninguna nota enlaza aquí todavía.").weak());
            } else {
                for backlink in self.backlinks.clone() {
                    let name = backlink
                        .strip_prefix(self.notes_dir.as_deref().unwrap_or(Path::new("")))
                        .unwrap_or(&backlink)
                        .display()
                        .to_string();
                    if ui.link(format!("<- {}", name)).clicked() {
                        action = Some(NoteLink {
                            target_name: name,
                            label: String::new(),
                            target: Some(backlink),
                            section: None,
                        });
                    }
                }
            }

            ui.add_space(14.0);
            ui.label(
                egui::RichText::new(format!("Menciones sin enlace ({})", unlinked.len())).strong(),
            );
            ui.separator();
            if unlinked.is_empty() {
                ui.label(
                    egui::RichText::new("Ninguna nota menciona este título sin enlazarlo.").weak(),
                );
            } else {
                for (path, excerpt) in &unlinked {
                    let name = path
                        .strip_prefix(self.notes_dir.as_deref().unwrap_or(Path::new("")))
                        .unwrap_or(path)
                        .display()
                        .to_string();
                    if ui.link(format!("~> {}", name)).clicked() {
                        action = Some(NoteLink {
                            target_name: name,
                            label: String::new(),
                            target: Some(path.clone()),
                            section: None,
                        });
                    }
                    if !excerpt.is_empty() {
                        ui.label(egui::RichText::new(excerpt).small().weak());
                    }
                }
            }
        });

        if let Some(link) = action {
            match link.target {
                Some(path) => self.open_path_with_section(path, link.section.as_deref()),
                None => {
                    self.status = format!("No existe la nota «{}»", link.target_name);
                }
            }
        }
    }

    fn note_folder(&self, path: &Path) -> String {
        let root = self.notes_dir.as_deref().unwrap_or(Path::new(""));
        path.strip_prefix(root)
            .unwrap_or(path)
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
            .map(|parent| parent.display().to_string())
            .unwrap_or_default()
    }

    fn graph_filtered_paths(&self) -> Option<HashSet<PathBuf>> {
        match &self.graph_filter {
            GraphFilter::All => None,
            GraphFilter::Neighborhood => {
                let Some(selected) = self.selected_note.clone() else {
                    return Some(HashSet::new());
                };
                let mut paths = HashSet::new();
                paths.insert(selected.clone());
                if let Some(links) = self.note_links.get(&selected) {
                    paths.extend(links.iter().cloned());
                }
                for (from, targets) in &self.note_links {
                    if targets.contains(&selected) {
                        paths.insert(from.clone());
                    }
                }
                Some(paths)
            }
            GraphFilter::Tag(tag) => Some(
                self.note_tags
                    .iter()
                    .filter(|(_, tags)| tags.contains(tag))
                    .map(|(path, _)| path.clone())
                    .collect(),
            ),
            GraphFilter::Folder(folder) => Some(
                self.notes
                    .iter()
                    .filter(|path| &self.note_folder(path) == folder)
                    .cloned()
                    .collect(),
            ),
        }
    }

    fn show_graph(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            if ui.button("<- Editor").clicked() {
                self.show_graph_view = false;
            }
            ui.label(egui::RichText::new("Vista de Grafo").strong());
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button("Ajustar").clicked() {
                    self.graph_needs_fit = true;
                }
                ui.label(format!("{:.0}%", self.graph_zoom * 100.0));
                if ui.button("+").clicked() {
                    self.graph_zoom = (self.graph_zoom * 1.25).clamp(0.35, 3.2);
                }
                if ui.button("−").clicked() {
                    self.graph_zoom = (self.graph_zoom * 0.8).clamp(0.35, 3.2);
                }
            });
        });
        ui.separator();

        let mut tags: Vec<String> = self.note_tags.values().flatten().cloned().collect();
        tags.sort();
        tags.dedup();
        let mut folders: Vec<String> = self
            .notes
            .iter()
            .map(|path| self.note_folder(path))
            .collect();
        folders.sort();
        folders.dedup();

        ui.horizontal_wrapped(|ui| {
            ui.label(egui::RichText::new("Filtro:").small().weak());
            if ui
                .selectable_label(self.graph_filter == GraphFilter::All, "Todas")
                .clicked()
            {
                self.graph_filter = GraphFilter::All;
                self.graph_needs_fit = true;
            }
            if ui
                .selectable_label(self.graph_filter == GraphFilter::Neighborhood, "Vecindario")
                .clicked()
            {
                self.graph_filter = GraphFilter::Neighborhood;
                self.graph_needs_fit = true;
            }
            for tag in tags.iter().take(12) {
                let filter = GraphFilter::Tag(tag.clone());
                if ui
                    .selectable_label(self.graph_filter == filter, format!("#{tag}"))
                    .clicked()
                {
                    self.graph_filter = filter;
                    self.graph_needs_fit = true;
                }
            }
            for folder in folders.iter().take(8) {
                let title = if folder.is_empty() {
                    "Raíz".to_string()
                } else {
                    folder.clone()
                };
                let filter = GraphFilter::Folder(folder.clone());
                if ui
                    .selectable_label(self.graph_filter == filter, title)
                    .clicked()
                {
                    self.graph_filter = filter;
                    self.graph_needs_fit = true;
                }
            }
        });
        ui.separator();

        let allowed = self.graph_filtered_paths();
        let visible = |path: &PathBuf| allowed.as_ref().is_none_or(|set| set.contains(path));
        if self.graph_nodes.iter().all(|node| !visible(&node.path)) {
            ui.centered_and_justified(|ui| {
                if self.graph_nodes.is_empty() {
                    ui.label("Abre una bóveda con notas `.md` para ver el grafo.");
                } else {
                    ui.label("No hay notas que coincidan con este filtro.");
                }
            });
            return;
        }

        let available = ui.available_size();
        let canvas_size = egui::vec2(available.x.max(80.0), (available.y - 22.0).max(80.0));
        let (rect, response) = ui.allocate_exact_size(canvas_size, egui::Sense::click_and_drag());
        let painter = ui.painter_at(rect);
        let center = rect.center();
        let dark = self.theme == ThemeMode::Dark;

        painter.rect_filled(
            rect,
            6.0,
            if dark {
                egui::Color32::from_gray(16)
            } else {
                egui::Color32::from_gray(246)
            },
        );
        painter.rect_stroke(
            rect,
            6.0,
            egui::Stroke::new(
                1.0_f32,
                if dark {
                    egui::Color32::from_gray(45)
                } else {
                    egui::Color32::from_gray(200)
                },
            ),
        );

        if self.graph_needs_fit {
            let mut min = egui::vec2(f32::INFINITY, f32::INFINITY);
            let mut max = egui::vec2(f32::NEG_INFINITY, f32::NEG_INFINITY);
            for node in self.graph_nodes.iter().filter(|node| visible(&node.path)) {
                min.x = min.x.min(node.pos.x);
                min.y = min.y.min(node.pos.y);
                max.x = max.x.max(node.pos.x);
                max.y = max.y.max(node.pos.y);
            }
            let span = (max - min) + egui::vec2(90.0, 90.0);
            let fit = (rect.width() / span.x.max(1.0))
                .min(rect.height() / span.y.max(1.0))
                .clamp(0.35, 3.0);
            self.graph_zoom = fit;
            self.graph_offset = -((min + max) * 0.5) * fit;
            self.graph_needs_fit = false;
        }

        let zoom_delta = ui.input(|i| i.zoom_delta());
        if (zoom_delta - 1.0).abs() > 0.001 {
            let pointer = response.hover_pos().unwrap_or(center);
            let old_zoom = self.graph_zoom;
            let new_zoom = (old_zoom * zoom_delta).clamp(0.35, 3.2);
            let world = (pointer - center - self.graph_offset) / old_zoom;
            self.graph_offset = pointer - center - world * new_zoom;
            self.graph_zoom = new_zoom;
        }

        if response.drag_started() {
            let start = response
                .interact_pointer_pos()
                .or_else(|| response.hover_pos())
                .unwrap_or(center);
            let mut hit = None;
            for node in self.graph_nodes.iter().filter(|node| visible(&node.path)) {
                let pos = center + self.graph_offset + node.pos.to_vec2() * self.graph_zoom;
                let radius = (16.0 * self.graph_zoom).clamp(10.0, 22.0) + 4.0;
                if (start - pos).length() <= radius {
                    hit = Some(node.path.clone());
                    break;
                }
            }
            self.graph_dragging = hit.clone();
            self.graph_panning = hit.is_none();
        }

        if response.dragged() {
            let delta = response.drag_delta();
            if let Some(path) = self.graph_dragging.clone() {
                if let Some(node) = self.graph_nodes.iter_mut().find(|n| n.path == path) {
                    node.pos += delta / self.graph_zoom;
                }
            } else if self.graph_panning {
                self.graph_offset += delta;
            }
        }

        if response.drag_stopped() {
            self.graph_dragging = None;
            self.graph_panning = false;
        }

        let positions: HashMap<PathBuf, egui::Pos2> = self
            .graph_nodes
            .iter()
            .filter(|node| visible(&node.path))
            .map(|node| {
                (
                    node.path.clone(),
                    center + self.graph_offset + node.pos.to_vec2() * self.graph_zoom,
                )
            })
            .collect();

        let selected = self.selected_note.as_ref();
        for node in self.graph_nodes.iter().filter(|node| visible(&node.path)) {
            for target_path in &node.links {
                if !visible(target_path) || node.path >= *target_path {
                    continue;
                }
                if let (Some(from), Some(to)) =
                    (positions.get(&node.path), positions.get(target_path))
                {
                    let involved = selected == Some(&node.path) || selected == Some(target_path);
                    painter.line_segment(
                        [*from, *to],
                        egui::Stroke::new(
                            if involved { 2.0_f32 } else { 1.0_f32 },
                            if involved {
                                egui::Color32::from_rgb(220, 190, 110)
                            } else {
                                if dark {
                                    egui::Color32::from_gray(75)
                                } else {
                                    egui::Color32::from_gray(160)
                                }
                            },
                        ),
                    );
                }
            }
        }

        let mut node_to_load = None;
        if response.clicked()
            && let Some(pointer) = response
                .interact_pointer_pos()
                .or_else(|| response.hover_pos())
        {
            for node in self.graph_nodes.iter().filter(|node| visible(&node.path)) {
                let pos = positions.get(&node.path).copied().unwrap_or(center);
                let radius = (16.0 * self.graph_zoom).clamp(10.0, 22.0) + 4.0;
                if (pointer - pos).length() <= radius {
                    node_to_load = Some(node.path.clone());
                    break;
                }
            }
        }

        for node in self.graph_nodes.iter().filter(|node| visible(&node.path)) {
            let pos = positions.get(&node.path).copied().unwrap_or(center);
            let radius = (16.0 * self.graph_zoom).clamp(10.0, 22.0);
            let hovered = response
                .hover_pos()
                .map(|p| (p - pos).length() <= radius + 4.0)
                .unwrap_or(false);
            let neighbor = selected
                .map(|s| {
                    self.note_links
                        .get(s)
                        .map(|v| v.contains(&node.path))
                        .unwrap_or(false)
                        || node.links.contains(s)
                })
                .unwrap_or(false);

            let color = if selected == Some(&node.path) {
                egui::Color32::GOLD
            } else if hovered {
                egui::Color32::from_rgb(255, 165, 95)
            } else if neighbor {
                egui::Color32::from_rgb(115, 200, 200)
            } else {
                egui::Color32::from_rgb(120, 160, 220)
            };

            if selected == Some(&node.path) {
                painter.add(egui::Shape::circle_stroke(
                    pos,
                    radius + 3.0,
                    egui::Stroke::new(
                        2.0_f32,
                        egui::Color32::from_rgba_unmultiplied(255, 215, 100, 110),
                    ),
                ));
            }

            painter.add(egui::Shape::circle_filled(pos, radius, color));
            painter.add(egui::Shape::circle_stroke(
                pos,
                radius,
                egui::Stroke::new(
                    1.0_f32,
                    if dark {
                        egui::Color32::from_gray(30)
                    } else {
                        egui::Color32::from_gray(80)
                    },
                ),
            ));

            let stem = node
                .path
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_else(|| "?".to_string());
            let label: String = stem.chars().take(18).collect();
            let label = if stem.chars().count() > 18 {
                format!("{}…", label)
            } else {
                label
            };
            painter.text(
                pos + egui::vec2(0.0, radius + 10.0),
                egui::Align2::CENTER_TOP,
                label,
                egui::FontId::proportional(11.0),
                if dark {
                    egui::Color32::from_gray(225)
                } else {
                    egui::Color32::from_gray(35)
                },
            );
        }

        if let Some(path) = node_to_load {
            self.load_note(path);
            self.show_graph_view = false;
        }

        ui.add_space(3.0);
        ui.label(
            egui::RichText::new(
                "Clic: abrir · Arrastra nodo: mover · Arrastra fondo: desplazar · Ctrl+rueda: zoom",
            )
            .weak()
            .small(),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_links_handles_alias_and_heading() {
        let regex = Regex::new(r"\[\[([^\]]+)\]\]").unwrap();
        let links = parse_links(&regex, "[[Fe]] y [[Gracia|regalo]] y [[Oracion#punto]]");
        assert_eq!(links, vec!["Fe", "Gracia", "Oracion"]);
    }

    #[test]
    fn collect_markdown_is_recursive_and_skips_hidden() {
        let base = std::env::temp_dir().join(format!("obsidian-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(base.join("Temas")).unwrap();
        fs::write(base.join("Raiz.md"), "").unwrap();
        fs::write(base.join("Temas/Hijo.md"), "").unwrap();
        fs::create_dir_all(base.join(".obsidian")).unwrap();
        fs::write(base.join(".obsidian/Oculto.md"), "").unwrap();

        let mut out = Vec::new();
        ObsidianApp::collect_markdown(&base, &mut out);

        let names: Vec<String> = out
            .iter()
            .map(|p| p.file_name().unwrap().to_string_lossy().to_string())
            .collect();
        assert!(names.contains(&"Raiz.md".to_string()));
        assert!(names.contains(&"Hijo.md".to_string()));
        assert!(!names.contains(&"Oculto.md".to_string()));

        fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn sanitize_note_name_replaces_unsafe_chars() {
        assert_eq!(sanitize_note_name("  Predicas/Fe:32  "), "Predicas-Fe-32");
        assert_eq!(sanitize_note_name("..."), "Nota");
    }

    #[test]
    fn civil_from_days_matches_epoch() {
        assert_eq!(notes_core::vault::civil_from_days(0), (1970, 1, 1));
    }

    #[test]
    fn parse_wiki_links_preserves_alias_label() {
        let regex = Regex::new(r"\[\[([^\]]+)\]\]").unwrap();
        let links = parse_wiki_links(&regex, "[[Gracia|regalo inmerecido]]");
        assert_eq!(links.len(), 1);
        assert_eq!(links[0].target_name, "Gracia");
        assert_eq!(links[0].label, "regalo inmerecido");
    }

    #[test]
    #[ignore = "llamada real a OmniRoute; requiere OMNI_TEST_KEY"]
    fn omniroute_call_smoke_test() {
        let key = std::env::var("OMNI_TEST_KEY").expect("OMNI_TEST_KEY");
        let answer = notes_core::ai::call_ai(
            "https://omni.palito-77-216-139-36.sslip.io/api/v1",
            &key,
            "auto/coding:free",
            "Responde solo: OK",
        )
        .expect("AI call");
        assert!(!answer.trim().is_empty());
    }

    #[test]
    fn preview_markdown_turns_wiki_links_into_hooked_links() {
        let app = ObsidianApp {
            note_content: "[[Fe]] y [[Gracia|regalo]]".to_string(),
            ..Default::default()
        };
        let (markdown, links) = app.build_preview_markdown();
        assert!(markdown.contains("[Fe](wiki:0)"));
        assert!(markdown.contains("[regalo](wiki:1)"));
        assert_eq!(links.len(), 2);
        assert_eq!(links[1].1, "Gracia");
    }
    #[test]
    fn unlinked_mentions_excludes_notes_that_already_link() {
        let dir = std::env::temp_dir().join(format!(
            "obsidian-mentions-test-{}-{}",
            std::process::id(),
            notes_core::vault::now_seconds()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("Predica.md"), "# Predica\n").unwrap();
        fs::write(
            dir.join("Mencion.md"),
            "Ayer hablé de Predica en la reunión.\n",
        )
        .unwrap();
        fs::write(dir.join("Enlazada.md"), "Ver [[Predica]].\n").unwrap();

        let mut app = ObsidianApp {
            notes_dir: Some(dir.clone()),
            ..Default::default()
        };
        app.refresh_notes();
        app.selected_note = Some(dir.join("Predica.md"));
        let mentions = app.unlinked_mentions();
        assert_eq!(mentions.len(), 1);
        assert!(mentions[0].0.ends_with("Mencion.md"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn ai_suggestions_only_include_existing_notes() {
        let mut index = HashMap::new();
        index.insert("Fe".to_string(), PathBuf::from("/tmp/Fe.md"));
        let app = ObsidianApp {
            ai_result: "Conecta [[Fe]] y [[Inexistente]] y [[Fe|fe]].\n".to_string(),
            vault_index: index,
            ..Default::default()
        };
        assert_eq!(app.extract_ai_suggestions(), vec!["Fe".to_string()]);
    }

    #[test]
    fn insert_wiki_link_at_cursor_marks_dirty() {
        let mut app = ObsidianApp {
            selected_note: Some(PathBuf::from("/tmp/Nota.md")),
            note_content: "Hola".to_string(),
            wiki_cursor: 4,
            ..Default::default()
        };
        app.insert_wiki_link("Fe");
        assert_eq!(app.note_content, "Hola [[Fe]]");
        assert!(app.dirty);
    }

    #[test]
    fn quick_capture_and_rename_delete_note() {
        let dir = std::env::temp_dir().join(format!(
            "obsidian-rebuilt-test-{}-{}",
            std::process::id(),
            notes_core::vault::now_seconds()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let mut app = ObsidianApp {
            notes_dir: Some(dir.clone()),
            ..Default::default()
        };
        app.refresh_notes();
        app.quick_capture_text = "Idea de prueba".to_string();
        app.save_quick_capture();
        let captured = app
            .notes
            .iter()
            .find(|path| {
                path.file_name()
                    .map(|name| name.to_string_lossy().contains("Idea de prueba"))
                    .unwrap_or(false)
            })
            .cloned()
            .expect("la captura debe crear una nota");
        let captured_content = fs::read_to_string(&captured).unwrap();
        assert_eq!(captured_content, "# Idea de prueba\n");
        app.rename_note(&captured, "Idea renombrada");
        let renamed = dir.join("Idea renombrada.md");
        assert!(renamed.exists());
        app.delete_note(&renamed);
        assert!(!renamed.exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn quick_capture_keeps_body_without_duplicating_title() {
        let dir = std::env::temp_dir().join(format!(
            "obsidian-rebuilt-capture-{}-{}",
            std::process::id(),
            notes_core::vault::now_seconds()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let mut app = ObsidianApp {
            notes_dir: Some(dir.clone()),
            ..Default::default()
        };
        app.refresh_notes();
        app.quick_capture_text = "Titulo\n\nCuerpo con #fe".to_string();
        app.save_quick_capture();

        let path = app.selected_note.clone().expect("captura seleccionada");
        let content = fs::read_to_string(&path).unwrap();
        assert_eq!(content, "# Titulo\n\nCuerpo con #fe\n");
        assert_eq!(content.matches("Titulo").count(), 1);
        assert_eq!(
            app.note_tags.get(&path).cloned().unwrap_or_default(),
            vec!["fe".to_string()]
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn rename_preserves_unsaved_content() {
        let dir = std::env::temp_dir().join(format!(
            "obsidian-rebuilt-rename-{}-{}",
            std::process::id(),
            notes_core::vault::now_seconds()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let mut app = ObsidianApp {
            notes_dir: Some(dir.clone()),
            ..Default::default()
        };
        app.refresh_notes();
        app.create_note(Some("Original"));
        let original = app.selected_note.clone().expect("nota original");
        app.note_content.push_str("Cambio sin guardar\n");
        app.dirty = true;

        app.rename_note(&original, "Renombrada");

        let renamed = dir.join("Renombrada.md");
        assert!(renamed.exists());
        assert!(!original.exists());
        let content = fs::read_to_string(&renamed).unwrap();
        assert!(content.contains("Cambio sin guardar"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn rename_updates_wiki_links_in_other_notes() {
        let dir = std::env::temp_dir().join(format!(
            "zera-rename-links-{}-{}",
            std::process::id(),
            notes_core::vault::now_seconds()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("Vieja.md"), "# Vieja\n").unwrap();
        fs::write(
            dir.join("Origen.md"),
            "Ver [[Vieja]], [[Vieja#punto]] y [[Vieja|alias]].\n",
        )
        .unwrap();

        let mut app = ObsidianApp {
            notes_dir: Some(dir.clone()),
            ..Default::default()
        };
        app.refresh_notes();
        app.rename_note(&dir.join("Vieja.md"), "Nueva");

        let updated = fs::read_to_string(dir.join("Origen.md")).unwrap();
        assert_eq!(
            updated,
            "Ver [[Nueva]], [[Nueva#punto]] y [[Nueva|alias]].\n"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn jump_to_section_moves_cursor_to_heading() {
        let mut app = ObsidianApp {
            note_content: "# Titulo\n\nTexto.\n\n## Punto\n\nContenido.\n".to_string(),
            ..Default::default()
        };
        assert!(app.jump_to_section("punto"));
        assert_eq!(app.pending_cursor, Some(18));
        assert!(!app.preview_mode);
    }
}
