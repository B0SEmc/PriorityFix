#![windows_subsystem = "windows"]

use sysinfo::Uid;
use sysinfo::{System, get_current_pid};
use windows::Win32::Foundation::CloseHandle;
use windows::Win32::System::Threading::{
    ABOVE_NORMAL_PRIORITY_CLASS, GetPriorityClass, HIGH_PRIORITY_CLASS, IDLE_PRIORITY_CLASS,
    NORMAL_PRIORITY_CLASS, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SET_INFORMATION,
    SetPriorityClass,
};

const DEFAULT_FLAGS: [&str; 4] = ["discord", "chrome", "spotify", "steam"];

#[derive(serde::Serialize, serde::Deserialize)]
struct Settings {
    flags: Vec<String>,
    show_all_matches: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            flags: DEFAULT_FLAGS.iter().map(|s| s.to_string()).collect(),
            show_all_matches: false,
        }
    }
}

impl Settings {
    fn path() -> Option<std::path::PathBuf> {
        let appdata = std::env::var_os("APPDATA")?;
        Some(
            std::path::Path::new(&appdata)
                .join("PriorityFix")
                .join("settings.json"),
        )
    }

    fn load() -> Self {
        Self::path()
            .and_then(|path| std::fs::read_to_string(path).ok())
            .and_then(|contents| serde_json::from_str(&contents).ok())
            .unwrap_or_default()
    }

    fn save(&self) {
        let Some(path) = Self::path() else {
            return;
        };
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        if let Ok(json) = serde_json::to_string_pretty(self) {
            let _ = std::fs::write(path, json);
        }
    }
}

struct ProcessInfo {
    pid: u32,
    name: String,
    priority: Priority,
}

enum Priority {
    High,
    AboveNormal,
    Normal,
    BelowNormal,
}

impl Priority {
    fn from_raw(raw: u32) -> Option<Self> {
        match raw {
            p if p == HIGH_PRIORITY_CLASS.0 => Some(Self::High),
            p if p == ABOVE_NORMAL_PRIORITY_CLASS.0 => Some(Self::AboveNormal),
            p if p == NORMAL_PRIORITY_CLASS.0 => Some(Self::Normal),
            p if p == IDLE_PRIORITY_CLASS.0 => Some(Self::BelowNormal),
            _ => None,
        }
    }

    fn is_elevated(&self) -> bool {
        matches!(self, Self::High | Self::AboveNormal)
    }

    fn label(&self) -> &'static str {
        match self {
            Self::High => "High",
            Self::AboveNormal => "Above Normal",
            Self::Normal => "Normal",
            Self::BelowNormal => "Below Normal",
        }
    }
}

struct ProcessScanner {
    sys: System,
    current_user: Option<Uid>,
}

impl ProcessScanner {
    fn new() -> Self {
        let mut sys = System::new_all();
        sys.refresh_all();

        let current_user = get_current_pid()
            .ok()
            .and_then(|pid| sys.process(pid).and_then(|p| p.user_id()).cloned());

        Self { sys, current_user }
    }

    fn scan(&mut self, flags: &[String], include_all: bool) -> Vec<ProcessInfo> {
        self.sys.refresh_all();

        let Some(user) = &self.current_user else {
            return Vec::new();
        };

        self.sys
            .processes()
            .values()
            .filter(|process| process.user_id() == Some(user))
            .filter(|process| matches_flags(process.name(), flags))
            .filter_map(|process| {
                let priority =
                    get_process_priority(process.pid().as_u32()).and_then(Priority::from_raw)?;
                Some(ProcessInfo {
                    pid: process.pid().as_u32(),
                    name: process.name().to_owned(),
                    priority,
                })
            })
            .filter(|process| include_all || process.priority.is_elevated())
            .collect()
    }
}

fn matches_flags(name: &str, flags: &[String]) -> bool {
    let name_lower = name.to_lowercase();
    flags.iter().any(|flag| name_lower.contains(flag))
}

fn get_process_priority(pid: u32) -> Option<u32> {
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let priority = GetPriorityClass(handle);
        let _ = CloseHandle(handle);

        if priority == 0 { None } else { Some(priority) }
    }
}

fn set_process_priority(pid: u32) -> Option<()> {
    unsafe {
        let handle = OpenProcess(PROCESS_SET_INFORMATION, false, pid).ok()?;
        SetPriorityClass(handle, NORMAL_PRIORITY_CLASS).ok()?;
        let _ = CloseHandle(handle);
        Some(())
    }
}

struct FixReport {
    fixed: u32,
    failed: u32,
}

impl FixReport {
    fn message(&self) -> String {
        if self.fixed == 0 && self.failed == 0 {
            return "No elevated process to fix.".to_string();
        }
        let failures = match self.failed {
            0 => String::new(),
            1 => format!(" ({} failure, try running as administrator)", self.failed),
            _ => format!(" ({} failures, try running as administrator)", self.failed),
        };
        format!("Priority lowered on {} process{}.", self.fixed, failures)
    }
}

fn main() -> Result<(), eframe::Error> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([520.0, 600.0])
            .with_min_inner_size([380.0, 400.0])
            .with_title("PriorityFix"),
        ..Default::default()
    };

    eframe::run_native(
        "PriorityFix",
        options,
        Box::new(|cc| Ok(Box::new(PriorityFixApp::new(cc)))),
    )
}

struct PriorityFixApp {
    scanner: ProcessScanner,
    settings: Settings,
    new_flag: String,
    processes: Vec<ProcessInfo>,
    fix_status: Option<String>,
}

impl PriorityFixApp {
    fn new(cc: &eframe::CreationContext<'_>) -> Self {
        configure_style(&cc.egui_ctx);

        let mut scanner = ProcessScanner::new();
        let settings = Settings::load();
        let processes = scanner.scan(&settings.flags, settings.show_all_matches);

        Self {
            scanner,
            settings,
            new_flag: String::new(),
            processes,
            fix_status: None,
        }
    }

    fn refresh(&mut self) {
        self.processes = self
            .scanner
            .scan(&self.settings.flags, self.settings.show_all_matches);
    }

    fn save_settings(&self) {
        self.settings.save();
    }

    fn apply_fix(&mut self) {
        let mut report = FixReport {
            fixed: 0,
            failed: 0,
        };

        for process in &self.processes {
            if !process.priority.is_elevated() {
                continue;
            }
            match set_process_priority(process.pid) {
                Some(_) => report.fixed += 1,
                None => report.failed += 1,
            }
        }

        self.fix_status = Some(report.message());
        self.refresh();
    }

    fn add_flag(&mut self) {
        let flag = self.new_flag.trim().to_lowercase();
        if !flag.is_empty() && !self.settings.flags.contains(&flag) {
            self.settings.flags.push(flag);
            self.save_settings();
            self.refresh();
        }
        self.new_flag.clear();
    }

    fn remove_flag(&mut self, index: usize) {
        self.settings.flags.remove(index);
        self.save_settings();
        self.refresh();
    }
}

impl eframe::App for PriorityFixApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        egui::CentralPanel::default().show(ctx, |ui| {
            ui.add_space(4.0);
            ui.heading("PriorityFix");
            ui.separator();

            self.render_actions(ui);
            self.render_status(ui);
            ui.separator();

            self.render_flags(ui);
            ui.separator();

            self.render_process_list(ui);
        });
    }
}

impl PriorityFixApp {
    fn render_actions(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            if ui.button("Refresh").clicked() {
                self.refresh();
                self.fix_status = None;
            }
            if ui.button("Fix Priority").clicked() {
                self.apply_fix();
            }
            if ui
                .checkbox(&mut self.settings.show_all_matches, "Show all matches")
                .changed()
            {
                self.save_settings();
                self.refresh();
            }
        });
    }

    fn render_status(&mut self, ui: &mut egui::Ui) {
        if let Some(status) = &self.fix_status {
            ui.add_space(4.0);
            ui.colored_label(egui::Color32::LIGHT_GREEN, status);
        }
    }

    fn render_flags(&mut self, ui: &mut egui::Ui) {
        ui.strong("Target programs");

        ui.horizontal(|ui| {
            let input = ui.add(
                egui::TextEdit::singleline(&mut self.new_flag)
                    .hint_text("Program name (e.g. discord)"),
            );
            let enter_pressed = input.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            if ui.button("Add").clicked() || enter_pressed {
                self.add_flag();
            }
        });

        let mut removed = None;
        ui.horizontal_wrapped(|ui| {
            for (index, flag) in self.settings.flags.iter().enumerate() {
                let chip = ui
                    .add(egui::Button::new(format!("{}  ❌", flag)).small())
                    .on_hover_text("Remove");
                if chip.clicked() {
                    removed = Some(index);
                }
            }
        });
        if let Some(index) = removed {
            self.remove_flag(index);
        }
    }

    fn render_process_list(&mut self, ui: &mut egui::Ui) {
        let elevated_count = self
            .processes
            .iter()
            .filter(|p| p.priority.is_elevated())
            .count();

        ui.strong(match self.settings.show_all_matches {
            true => format!("Matching processes ({} elevated)", elevated_count),
            false => format!("Elevated processes ({})", elevated_count),
        });

        egui::ScrollArea::vertical()
            .id_salt("processes_scroll")
            .max_width(f32::INFINITY)
            .auto_shrink([false, false])
            .show(ui, |ui| match self.processes.is_empty() {
                true => {
                    ui.label("No matching process detected.");
                }
                false => {
                    self.render_process_grid(ui);
                }
            });
    }

    fn render_process_grid(&self, ui: &mut egui::Ui) {
        egui::Grid::new("processes_grid")
            .num_columns(3)
            .spacing([20.0, 6.0])
            .striped(true)
            .show(ui, |ui| {
                ui.strong("PID");
                ui.strong("Process");
                ui.strong("Priority");
                ui.end_row();

                for process in &self.processes {
                    ui.label(process.pid.to_string());
                    ui.label(&process.name);
                    ui.label(process.priority.label());
                    ui.end_row();
                }
            });
    }
}

fn configure_style(ctx: &egui::Context) {
    use egui::{FontFamily, FontId, TextStyle};

    let mut style = (*ctx.style()).clone();
    style.text_styles = [
        (
            TextStyle::Heading,
            FontId::new(24.0, FontFamily::Proportional),
        ),
        (TextStyle::Body, FontId::new(15.0, FontFamily::Proportional)),
        (
            TextStyle::Button,
            FontId::new(15.0, FontFamily::Proportional),
        ),
        (
            TextStyle::Small,
            FontId::new(12.0, FontFamily::Proportional),
        ),
        (
            TextStyle::Monospace,
            FontId::new(14.0, FontFamily::Monospace),
        ),
    ]
    .into();
    style.spacing.item_spacing = egui::vec2(8.0, 6.0);
    ctx.set_style(style);
}
