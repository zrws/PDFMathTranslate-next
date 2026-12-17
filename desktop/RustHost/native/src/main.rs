#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]
mod controller;
use controller::Cancel;
use eframe::egui::{self, Color32, RichText};
use serde_json::{Value, json};
use std::{
    path::PathBuf,
    sync::{atomic::Ordering, mpsc},
    thread,
    time::Duration,
};

enum Event {
    Progress(usize, f32),
    Done(usize, String, bool),
    Stopped,
}
#[derive(Default)]
struct Entry {
    file: PathBuf,
    status: String,
    progress: f32,
    completed: bool,
}
#[derive(Default)]
struct App {
    files: Vec<Entry>,
    folder: String,
    url: String,
    model: String,
    key: String,
    mode: usize,
    min_text_length: Option<u32>,
    rx: Option<mpsc::Receiver<Event>>,
    cancel: Cancel,
    task: Option<thread::JoinHandle<()>>,
    notice: String,
}
impl Drop for App {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Release);
        if let Some(t) = self.task.take() {
            let _ = t.join();
        }
    }
}
fn destination(
    folder: &std::path::Path,
    file: &std::path::Path,
    reserved: &mut std::collections::HashSet<String>,
) -> PathBuf {
    let stem = file.file_stem().unwrap_or_default().to_string_lossy();
    let mut name = format!("{stem}-译文");
    let mut n = 1;
    while folder.join(&name).symlink_metadata().is_ok() || !reserved.insert(name.to_lowercase()) {
        n += 1;
        name = format!("{stem}-译文-{n}");
    }
    folder.join(name)
}
impl App {
    fn add(&mut self, file: PathBuf) {
        if file.is_file()
            && file
                .extension()
                .is_some_and(|s| s.eq_ignore_ascii_case("pdf"))
            && !self.files.iter().any(|e| e.file == file)
        {
            self.files.push(Entry {
                file,
                ..Default::default()
            })
        }
    }
    fn start(&mut self) {
        let folder = PathBuf::from(&self.folder);
        if self.files.is_empty()
            || (!self.folder.is_empty() && (!folder.is_absolute() || !folder.is_dir()))
        {
            self.notice = "请选择 PDF 和现有的输出文件夹".into();
            return;
        }
        if [self.url.trim(), self.model.trim(), self.key.trim()].contains(&"") {
            self.notice = "请填写兼容 OpenAI 的服务地址、模型和密钥".into();
            return;
        }
        if !controller::worker().is_ok_and(|p| p.is_file()) {
            self.notice = "程序目录中找不到 pdfmath-brayer".into();
            return;
        }
        let (tx, rx) = mpsc::channel();
        self.rx = Some(rx);
        self.cancel = Cancel::default();
        let stop = self.cancel.clone();
        let mut jobs = vec![];
        let mut reserved = std::collections::HashMap::new();
        for row in &mut self.files {
            // Adding a file or retrying a failure must not resubmit successful jobs.
            if row.completed {
                jobs.push(None);
                continue;
            }
            let parent = if self.folder.is_empty() {
                row.file.parent().unwrap_or(&folder)
            } else {
                &folder
            };
            let out = destination(
                parent,
                &row.file,
                reserved.entry(parent.to_owned()).or_default(),
            );
            row.progress = 0.;
            row.status = "等候翻译".into();
            jobs.push(Some(json!({"input":row.file,"output":out,"base_url":self.url.trim(),
                "min_text_length": self.min_text_length.unwrap_or(5),
                "model":self.model.trim(),"api_key":self.key.trim(),"mode":(["both","mono","dual"][self.mode])})));
        }
        self.notice.clear();
        self.task = Some(thread::spawn(move || {
            for (i, job) in jobs.into_iter().enumerate() {
                let Some(req) = job else { continue };
                if stop.load(Ordering::Acquire) {
                    break;
                }
                let _ = tx.send(Event::Progress(i, 0.));
                let result = controller::run(&req, &stop, |p| {
                    let _ = tx.send(Event::Progress(i, p));
                });
                let success = result.is_ok();
                let status = match result {
                    Ok(_) => format!("完成  {}/result", req["output"].as_str().unwrap()),
                    Err(e) if e.kind() == std::io::ErrorKind::Interrupted => "已取消".into(),
                    Err(e) => format!("未完成  {e}"),
                };
                let _ = tx.send(Event::Done(i, status, success));
            }
            let _ = tx.send(Event::Stopped);
        }));
    }
    fn poll(&mut self) {
        let Some(rx) = &self.rx else { return };
        loop {
            match rx.try_recv() {
                Ok(Event::Progress(i, p)) => {
                    self.files[i].progress = p;
                    self.files[i].status = format!("翻译中  {:.0}%", p * 100.);
                }
                Ok(Event::Done(i, s, success)) => {
                    self.files[i].status = s;
                    self.files[i].completed = success;
                }
                Err(mpsc::TryRecvError::Empty) => break,
                _ => {
                    self.rx = None;
                    if let Some(t) = self.task.take() {
                        let _ = t.join();
                    }
                    for e in &mut self.files {
                        if e.status == "等候翻译" || e.status.starts_with("翻译中") {
                            e.status = "已停止".into();
                        }
                    }
                    self.notice = "任务结束。重试只处理未完成的文件，已有目录将保留。".into();
                    break;
                }
            }
        }
    }
}
impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        self.draw(ctx);
    }
}
impl App {
    fn draw(&mut self, ctx: &egui::Context) {
        self.poll();
        let busy = self.rx.is_some();
        if busy {
            ctx.request_repaint_after(Duration::from_millis(100));
        } else {
            for f in ctx.input(|i| i.raw.dropped_files.clone()) {
                if let Some(p) = f.path {
                    self.add(p)
                }
            }
        }
        egui::CentralPanel::default().show(ctx, |ui| {
            ui.spacing_mut().item_spacing = egui::vec2(10., 10.);
            ui.add_space(8.);
            ui.horizontal(|ui| {
                ui.heading("PDFMathTranslate");
                ui.label(
                    RichText::new("Rust 预览版    英文 → 简体中文")
                        .color(Color32::from_rgb(35, 115, 112)),
                );
            });
            ui.separator();
            ui.add_enabled_ui(!busy, |ui| {
                egui::Grid::new("provider").num_columns(2).show(ui, |ui| {
                    for (name, value, secret) in [
                        ("服务地址", &mut self.url, false),
                        ("模型", &mut self.model, false),
                        ("密钥", &mut self.key, true),
                        ("输出位置", &mut self.folder, false),
                    ] {
                        ui.label(name);
                        ui.add(
                            egui::TextEdit::singleline(value)
                                .hint_text(if name == "输出位置" {
                                    "留空时保存到各自源文件旁"
                                } else {
                                    ""
                                })
                                .password(secret)
                                .desired_width(466.),
                        );
                        ui.end_row();
                    }
                    ui.label("最短翻译长度");
                    ui.horizontal(|ui| {
                        ui.add(egui::DragValue::new(self.min_text_length.get_or_insert(5)));
                        ui.label("字符，短于此值的正文保留原文");
                    });
                    ui.end_row();
                });
                ui.horizontal(|ui| {
                    #[cfg(windows)]
                    if ui.button("选择输出文件夹").clicked()
                        && let Some(p) = rfd::FileDialog::new().pick_folder()
                    {
                        self.folder = p.to_string_lossy().into_owned();
                    }
                    for (i, name) in ["同时输出", "仅译文", "双语对照"].iter().enumerate()
                    {
                        ui.selectable_value(&mut self.mode, i, *name);
                    }
                });
                ui.label("正文将发送到指定服务。密钥仅用于当前会话。");
            });
            ui.separator();
            ui.horizontal(|ui| {
                #[cfg(windows)]
                if ui
                    .add_enabled(!busy, egui::Button::new("添加 PDF"))
                    .clicked()
                    && let Some(paths) = rfd::FileDialog::new()
                        .add_filter("PDF", &["pdf"])
                        .pick_files()
                {
                    for p in paths {
                        self.add(p)
                    }
                }
                ui.label(format!("队列  {} 份", self.files.len()));
                if ui
                    .add_enabled(!busy, egui::Button::new("清空队列"))
                    .clicked()
                {
                    self.files.clear();
                }
                if busy {
                    if ui.button("取消全部").clicked() {
                        self.cancel.store(true, Ordering::Release);
                    }
                } else if ui.button("开始翻译").clicked() {
                    self.start();
                }
            });
            ui.label(&self.notice);
            egui::ScrollArea::vertical().show(ui, |ui| {
                if self.files.is_empty() {
                    ui.add_space(30.);
                    ui.vertical_centered(|ui| {
                        ui.heading("将 PDF 拖到这里");
                        ui.label("按顺序翻译，每份文档单独保存。");
                    });
                }
                for e in &self.files {
                    ui.group(|ui| {
                        ui.label(
                            RichText::new(e.file.file_name().unwrap().to_string_lossy()).strong(),
                        )
                        .on_hover_text(e.file.display().to_string());
                        ui.label(&e.status);
                        ui.add(egui::ProgressBar::new(e.progress).desired_height(5.));
                    });
                }
            });
        });
    }
}
fn main() -> eframe::Result {
    // Exercise the same process controller from automated, display-free tests.
    if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--native")) {
        let request: Value =
            serde_json::from_reader(std::io::stdin().lock()).unwrap_or(Value::Null);
        match controller::run(&request, &Default::default(), |_| {}) {
            Ok(outputs) => println!("{outputs}"),
            Err(e) => {
                eprintln!("{e}");
                std::process::exit(1)
            }
        }
        return Ok(());
    }
    let mut app = App::default();
    for file in std::env::args_os().skip(1) {
        if let Ok(path) = PathBuf::from(file).canonicalize() {
            app.add(path)
        }
    }
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([740., 650.])
            .with_min_inner_size([610., 510.]),
        ..Default::default()
    };
    eframe::run_native(
        "PDFMathTranslate",
        options,
        Box::new(move |cc| {
            let mut fonts = egui::FontDefinitions::default();
            let mut paths = vec![];
            if let Some(root) = std::env::var_os("WINDIR") {
                paths.push(PathBuf::from(root).join("Fonts/msyh.ttc"));
            }
            if let Some(home) = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME"))
            {
                paths.push(
                    PathBuf::from(home).join(".cache/babeldoc/fonts/SourceHanSansCN-Regular.ttf"),
                );
            }
            if let Some(bytes) = paths.iter().find_map(|p| std::fs::read(p).ok()) {
                fonts
                    .font_data
                    .insert("Chinese".into(), egui::FontData::from_owned(bytes).into());
                for list in fonts.families.values_mut() {
                    list.push("Chinese".into())
                }
            }
            cc.egui_ctx.set_fonts(fonts);
            cc.egui_ctx.set_visuals(egui::Visuals::light());
            Ok(Box::new(app))
        }),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn queue_reserves_distinct_names() {
        let mut used = Default::default();
        let root = std::path::Path::new("output");
        assert_eq!(
            destination(root, "a/Test.pdf".as_ref(), &mut used),
            root.join("Test-译文")
        );
        assert_eq!(
            destination(root, "b/test.PDF".as_ref(), &mut used),
            root.join("test-译文-2")
        );
    }

    #[test]
    fn preserves_existing_output_on_retry() {
        let root = std::env::temp_dir().join(format!("pdfmath-test-{}", std::process::id()));
        std::fs::create_dir(&root).unwrap();
        let existing = root.join("A-译文");
        std::fs::create_dir(&existing).unwrap();
        assert_eq!(
            destination(&root, "A.pdf".as_ref(), &mut Default::default()),
            root.join("A-译文-2")
        );
        std::fs::remove_dir(existing).unwrap();
        std::fs::remove_dir(root).unwrap();
    }
    #[test]
    fn headless_frame_and_cancelled_queue() {
        let mut app = App::default();
        let (tx, rx) = mpsc::channel();
        app.rx = Some(rx);
        for name in ["a.pdf", "b.pdf"] {
            app.files.push(Entry {
                file: name.into(),
                status: "等候翻译".into(),
                progress: 0.,
                completed: false,
            });
        }
        tx.send(Event::Progress(0, 0.45)).unwrap();
        let ctx = egui::Context::default();
        let out = ctx.run(Default::default(), |ctx| app.draw(ctx));
        assert!(!out.shapes.is_empty());
        assert_eq!(app.files[0].progress, 0.45);
        tx.send(Event::Done(0, "已取消".into(), false)).unwrap();
        tx.send(Event::Stopped).unwrap();
        app.poll();
        assert!(app.rx.is_none());
        assert_eq!(app.files[0].status, "已取消");
        assert_eq!(app.files[1].status, "已停止");
    }
}
