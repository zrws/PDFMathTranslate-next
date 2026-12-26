use crate::{Message, Request, text};
use anyhow::{Result, bail, ensure};
use serde_json::{Value, json};
use std::{
    cell::{Cell, RefCell},
    collections::VecDeque,
    os::windows::io::{FromRawHandle, OwnedHandle},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, mpsc},
};
use tokio::sync::mpsc::Sender;
use webview2_com::{Microsoft::Web::WebView2::Win32::*, *};
use windows::{
    Win32::{
        Foundation::*,
        Graphics::Dwm::*,
        System::{Com::*, LibraryLoader::GetModuleHandleW, Registry::*, Threading::CreateMutexW},
        UI::{HiDpi::*, Shell::*, WindowsAndMessaging::*},
    },
    core::{HSTRING, Interface, PCWSTR, PWSTR, w},
};

include!(concat!(env!("OUT_DIR"), "/easyui.rs"));
const ENTRY: &str = "https://pdfmathtranslate.local/index.html";
const WAKE: u32 = WM_APP + 1;
thread_local! {
    static CONTROLLER:RefCell<Option<ICoreWebView2Controller>>=const{RefCell::new(None)};
    static BUSY:Cell<bool>=const{Cell::new(false)};
    static MINIMIZED:Cell<bool>=const{Cell::new(false)};
    static FRAMES: RefCell<crate::frames::Frames> = RefCell::default();
    static LAST_STATE:RefCell<Option<Value>>=const{RefCell::new(None)};
}
unsafe fn send_message(view: &ICoreWebView2, message: Value) {
    let json = FRAMES.with_borrow_mut(|frames| frames.next(message));
    if unsafe { view.PostWebMessageAsJson(&HSTRING::from(json.to_string())) }.is_err() {
        FRAMES.with_borrow_mut(crate::frames::Frames::reset);
    }
}

pub fn downloads() -> Result<PathBuf> {
    unsafe {
        Ok(CoTaskMemPWSTR::from(SHGetKnownFolderPath(
            &FOLDERID_Downloads,
            KF_FLAG_DEFAULT,
            None,
        )?)
        .to_string()
        .into())
    }
}
pub fn system_dark() -> bool {
    let mut mode = 1u32;
    unsafe {
        let _ = RegGetValueW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"),
            w!("AppsUseLightTheme"),
            RRF_RT_REG_DWORD,
            None,
            Some((&mut mode as *mut u32).cast()),
            Some(&mut 4),
        );
    }
    mode == 0
}
pub fn alert(error: &str) {
    unsafe {
        MessageBoxW(
            None,
            &HSTRING::from(error),
            w!("PDFMathTranslate"),
            MB_ICONERROR,
        );
    }
}
fn hwnd(id: usize) -> HWND {
    HWND(id as *mut _)
}
pub fn confirm(id: usize, text: &str) -> bool {
    unsafe {
        MessageBoxW(
            Some(hwnd(id)),
            &HSTRING::from(text),
            w!("PDFMathTranslate"),
            MB_YESNO | MB_DEFBUTTON2 | MB_ICONQUESTION,
        ) == IDYES
    }
}
pub fn open(id: usize, path: &Path, folder: bool) -> Result<()> {
    ensure!(
        path.is_absolute()
            && path.is_file()
            && path
                .extension()
                .is_some_and(|s| s.eq_ignore_ascii_case("pdf") || s.eq_ignore_ascii_case("csv")),
        "结果文件已移动，请重新保存。"
    );
    unsafe {
        if folder {
            let item = ILCreateFromPathW(&HSTRING::from(path.as_os_str()));
            ensure!(!item.is_null(), "无法定位结果文件");
            let result = SHOpenFolderAndSelectItems(item, None, 0);
            ILFree(Some(item));
            result?;
        } else {
            let result = ShellExecuteW(
                Some(hwnd(id)),
                w!("open"),
                &HSTRING::from(path.as_os_str()),
                None,
                None,
                SW_SHOW,
            );
            ensure!(result.0 as isize > 32, "无法打开结果文件");
        }
    }
    Ok(())
}

pub async fn pick(id: usize, action: String) -> Result<Vec<PathBuf>> {
    tokio::task::spawn_blocking(move || unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
        let result = (|| -> Result<Vec<PathBuf>> {
            let dialog: IFileOpenDialog =
                CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?;
            let mut flags = dialog.GetOptions()?
                | FOS_FORCEFILESYSTEM
                | FOS_DONTADDTORECENT
                | FOS_PATHMUSTEXIST;
            if action == "folder" {
                flags |= FOS_PICKFOLDERS;
                dialog.SetTitle(w!("选择保存目录"))?;
            } else {
                flags |= FOS_FILEMUSTEXIST;
                let (title, ext) = if action == "browsePdf" {
                    flags |= FOS_ALLOWMULTISELECT;
                    (w!("选择待翻译 PDF"), w!("*.pdf"))
                } else {
                    (w!("导入术语表"), w!("*.csv"))
                };
                dialog.SetTitle(title)?;
                dialog.SetFileTypes(&[Common::COMDLG_FILTERSPEC {
                    pszName: title,
                    pszSpec: ext,
                }])?;
            }
            dialog.SetOptions(flags)?;
            if let Err(error) = dialog.Show(Some(hwnd(id))) {
                if error.code() == ERROR_CANCELLED.to_hresult() {
                    return Ok(vec![]);
                }
                return Err(error.into());
            }
            let files = dialog.GetResults()?;
            let mut paths = Vec::new();
            for i in 0..files.GetCount()? {
                let name = files.GetItemAt(i)?.GetDisplayName(SIGDN_FILESYSPATH)?;
                paths.push(CoTaskMemPWSTR::from(name).to_string().into());
            }
            Ok(paths)
        })();
        CoUninitialize();
        result
    })
    .await?
}

fn local_resource(url: &str) -> bool {
    url == ENTRY
        || url
            .strip_prefix("https://pdfmathtranslate.local/assets/")
            .is_some_and(|name| {
                !name.is_empty()
                    && !name.contains("..")
                    && name
                        .bytes()
                        .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
            })
}

fn read(
    getter: impl FnOnce(*mut PWSTR) -> windows::core::Result<()>,
) -> windows::core::Result<String> {
    let mut raw = PWSTR::null();
    getter(&mut raw)?;
    Ok(CoTaskMemPWSTR::from(raw).to_string())
}

fn attached_file(args: &ICoreWebView2WebMessageReceivedEventArgs) -> Option<PathBuf> {
    unsafe {
        let files = args
            .cast::<ICoreWebView2WebMessageReceivedEventArgs2>()
            .ok()?
            .AdditionalObjects()
            .ok()?;
        let mut count = 0;
        files.Count(&mut count).ok()?;
        if count != 1 {
            return None;
        }
        let file = files
            .GetValueAtIndex(0)
            .ok()?
            .cast::<ICoreWebView2File>()
            .ok()?;
        Some(read(|out| file.Path(out)).ok()?.into())
    }
}

fn configure(
    host: HWND,
    view: &ICoreWebView2,
    env: ICoreWebView2Environment,
    tx: Sender<Message>,
) -> Result<()> {
    unsafe {
        let settings = view.Settings()?.cast::<ICoreWebView2Settings4>()?;
        settings.SetAreHostObjectsAllowed(false)?;
        settings.SetAreDevToolsEnabled(false)?;
        settings.SetAreDefaultContextMenusEnabled(false)?;
        settings.SetAreBrowserAcceleratorKeysEnabled(false)?;
        settings.SetIsStatusBarEnabled(false)?;
        settings
            .cast::<ICoreWebView2Settings9>()?
            .SetIsNonClientRegionSupportEnabled(true)?;
        settings.SetIsGeneralAutofillEnabled(false)?;
        settings.SetIsPasswordAutosaveEnabled(false)?;
        let mut token = 0;
        view.add_NavigationStarting(
            &NavigationStartingEventHandler::create(Box::new(|_, args| {
                if let Some(a) = args {
                    a.SetCancel(read(|s| a.Uri(s)).as_deref() != Ok(ENTRY))?;
                }
                Ok(())
            })),
            &mut token,
        )?;
        view.add_FrameNavigationStarting(
            &NavigationStartingEventHandler::create(Box::new(|_, args| {
                if let Some(a) = args {
                    a.SetCancel(true)?;
                }
                Ok(())
            })),
            &mut token,
        )?;
        view.add_NewWindowRequested(
            &NewWindowRequestedEventHandler::create(Box::new(|_, args| {
                if let Some(a) = args {
                    a.SetHandled(true)?;
                }
                Ok(())
            })),
            &mut token,
        )?;
        view.add_PermissionRequested(
            &PermissionRequestedEventHandler::create(Box::new(|_, args| {
                if let Some(a) = args {
                    a.SetState(COREWEBVIEW2_PERMISSION_STATE_DENY)?;
                }
                Ok(())
            })),
            &mut token,
        )?;
        view.cast::<ICoreWebView2_4>()?.add_DownloadStarting(
            &DownloadStartingEventHandler::create(Box::new(|_, args| {
                if let Some(a) = args {
                    a.SetCancel(true)?;
                }
                Ok(())
            })),
            &mut token,
        )?;
        view.cast::<ICoreWebView2_22>()?
            .AddWebResourceRequestedFilterWithRequestSourceKinds(
                w!("*"),
                COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL,
                COREWEBVIEW2_WEB_RESOURCE_REQUEST_SOURCE_KINDS_ALL,
            )?;
        view.add_WebResourceRequested(
            &WebResourceRequestedEventHandler::create(Box::new(move |_, args| {
                if let Some(a) = args {
                    let req = a.Request()?;
                    let url=read(|out|req.Uri(out))?;
                    if local_resource(&url) && let Some((mime,body))=resource(&url) {
                        let stream=SHCreateMemStream(Some(body)).ok_or_else(windows::core::Error::from_thread)?;
                        let headers=HSTRING::from(format!("Content-Type: {mime}\r\nX-Content-Type-Options: nosniff\r\nCache-Control: no-store"));
                        let response=env.CreateWebResourceResponse(&stream,200,w!("OK"),&headers)?;
                        a.SetResponse(&response)?;
                    } else {
                        let denied =
                            env.CreateWebResourceResponse(None, 403, w!("Forbidden"), w!(""))?;
                        a.SetResponse(&denied)?;
                    }
                }
                Ok(())
            })),
            &mut token,
        )?;
        let connected = Cell::new(false);
        let host_id = host.0 as usize;
        view.add_WebMessageReceived(&WebMessageReceivedEventHandler::create(Box::new(move|sender,args|{
            let Some(a)=args else{return Ok(())};
            if read(|s|a.Source(s))?!=ENTRY{return Ok(());}
            let raw=read(|s|a.WebMessageAsJson(s))?;
            if raw.encode_utf16().count()>50000{return Ok(());}
            let Ok(mut msg)=serde_json::from_str::<Value>(&raw) else{return Ok(())};
            let action=text(&msg["action"]).to_string();
            let id=msg["id"].as_u64().unwrap_or_default();
            if action=="ready"{FRAMES.with_borrow_mut(crate::frames::Frames::reset);connected.set(true);}
            else if !connected.get()||id==0||id>i32::MAX as u64{return Ok(());}
            if action=="window" {
                let w=hwnd(host_id);
                let op=text(&msg["data"]["op"]);
                let sent=match op {
                    "resize" if !IsZoomed(w).as_bool()=>{
                        let edge=match text(&msg["data"]["edge"]){
                            "left"=>WMSZ_LEFT,"right"=>WMSZ_RIGHT,"top"=>WMSZ_TOP,"bottom"=>WMSZ_BOTTOM,
                            "tl"=>WMSZ_TOPLEFT,"tr"=>WMSZ_TOPRIGHT,"bl"=>WMSZ_BOTTOMLEFT,"br"=>WMSZ_BOTTOMRIGHT,
                            _=>return Ok(()),
                        };
                        let mut p=POINT::default();
                        GetCursorPos(&mut p)?;
                        let pos=(p.x as u16 as u32)|((p.y as u16 as u32)<<16);
                        let _=windows::Win32::UI::Input::KeyboardAndMouse::ReleaseCapture();
                        PostMessageW(Some(w),WM_SYSCOMMAND,WPARAM((SC_SIZE | edge) as usize),LPARAM(pos as isize))
                    }
                    "resize"=>Ok(()),
                    "close"=>PostMessageW(Some(w),WM_CLOSE,WPARAM(0),LPARAM(0)),
                    "minimize"=>PostMessageW(Some(w),WM_SYSCOMMAND,WPARAM(SC_MINIMIZE as usize),LPARAM(0)),
                    "toggle"=>PostMessageW(Some(w),WM_SYSCOMMAND,WPARAM(if IsZoomed(w).as_bool(){SC_RESTORE}else{SC_MAXIMIZE} as usize),LPARAM(0)),
                    "query"=>Ok(()),
                    _=>return Ok(()),
                };
                if let Some(view)=sender{
                    view.PostWebMessageAsJson(&HSTRING::from(json!({"type":"reply","id":id,"ok":sent.is_ok(),"data":IsZoomed(w).as_bool()}).to_string()))?;
                }
                return Ok(());
            }
            let file=if action=="import"{attached_file(&a)}else{None};
            let data=msg.get_mut("data").map(Value::take).unwrap_or_default();
            if tx.try_send(Message::Request(Request{id,action,data,file})).is_err() &&
                let Some(sender)=sender {
                sender.PostWebMessageAsJson(&HSTRING::from(json!({"type":"reply","id":id,"ok":false,"data":"操作过于频繁，请稍后重试。"}).to_string()))?;
            }
            Ok(())
        })),&mut token)?;
        view.Navigate(&HSTRING::from(ENTRY))?;
    }
    Ok(())
}

fn attach(
    parent: HWND,
    profile: &Path,
) -> Result<(ICoreWebView2Environment, ICoreWebView2Controller)> {
    let (tx, rx) = mpsc::channel();
    let dir = HSTRING::from(profile.as_os_str());
    CreateCoreWebView2EnvironmentCompletedHandler::wait_for_async_operation(
        Box::new(move |handler| unsafe {
            CreateCoreWebView2EnvironmentWithOptions(None, &dir, None, &handler)
                .map_err(webview2_com::Error::WindowsError)
        }),
        Box::new(move |hr, env| {
            hr?;
            let _ = tx.send(env);
            Ok(())
        }),
    )?;
    let env = rx
        .recv()?
        .ok_or_else(|| anyhow::anyhow!("无法创建 WebView2 环境"))?;
    let copy = env.clone();
    let (tx, rx) = mpsc::channel();
    CreateCoreWebView2ControllerCompletedHandler::wait_for_async_operation(
        Box::new(move |handler| unsafe {
            copy.CreateCoreWebView2Controller(parent, &handler)
                .map_err(webview2_com::Error::WindowsError)
        }),
        Box::new(move |hr, controller| {
            hr?;
            let _ = tx.send(controller);
            Ok(())
        }),
    )?;
    Ok((
        env,
        rx.recv()?
            .ok_or_else(|| anyhow::anyhow!("无法初始化 WebView2 窗口"))?,
    ))
}

fn resize(window: HWND) {
    let controller = CONTROLLER.with_borrow(Clone::clone);
    if let Some(c) = controller {
        unsafe {
            let mut r = RECT::default();
            if GetClientRect(window, &mut r).is_ok() && r.right > 0 && r.bottom > 0 {
                let _ = c.SetBounds(r);
            }
        }
    }
}

unsafe extern "system" fn proc(w: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_NCCALCSIZE => {
                // Keep the system resize frame, Alt+Space and snap behavior. The web
                // client owns the caption area. Maximized windows must leave the taskbar clear.
                if wp.0 != 0 && IsZoomed(w).as_bool() {
                    use windows::Win32::Graphics::Gdi::*;
                    let rect = &mut (*(lp.0 as *mut NCCALCSIZE_PARAMS)).rgrc[0];
                    let monitor = MonitorFromRect(rect, MONITOR_DEFAULTTONEAREST);
                    let mut info = MONITORINFO {
                        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
                        ..Default::default()
                    };
                    if GetMonitorInfoW(monitor, &mut info).as_bool() {
                        *rect = info.rcWork;
                    }
                }
                return LRESULT(0);
            }
            WM_SIZE => {
                resize(w);
                if let Some(c) = CONTROLLER.with_borrow(Clone::clone)
                    && let Ok(view) = c.CoreWebView2()
                {
                    let minimized = wp.0 == SIZE_MINIMIZED as usize;
                    if MINIMIZED.replace(minimized) != minimized {
                        // WebView2 can evict renderer caches while the independent
                        // native worker continues to run, cancel and export.
                        let _ = c.SetIsVisible(!minimized);
                        if let Ok(v) = view.cast::<ICoreWebView2_19>() {
                            let level = if minimized {
                                COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW
                            } else {
                                COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL
                            };
                            let _ = v.SetMemoryUsageTargetLevel(level);
                        }
                        if !minimized && let Some(last) = LAST_STATE.take() {
                            send_message(&view, last);
                        }
                    }
                    let _ = view.PostWebMessageAsJson(&HSTRING::from(
                        json!({"type":"windowState","maximized":IsZoomed(w).as_bool()}).to_string(),
                    ));
                }
            }
            WM_MOVE => {
                if let Some(c) = CONTROLLER.with_borrow(Clone::clone) {
                    let _ = c.NotifyParentWindowPositionChanged();
                }
            }
            WM_GETMINMAXINFO => {
                let info = &mut *(lp.0 as *mut MINMAXINFO);
                let dpi = GetDpiForWindow(w).max(96) as i32;
                info.ptMinTrackSize = POINT {
                    x: 640 * dpi / 96,
                    y: 480 * dpi / 96,
                };
                return LRESULT(0);
            }
            WM_DPICHANGED => {
                let r = &*(lp.0 as *const RECT);
                let _ = SetWindowPos(
                    w,
                    None,
                    r.left,
                    r.top,
                    r.right - r.left,
                    r.bottom - r.top,
                    SWP_NOZORDER | SWP_NOACTIVATE,
                );
                return LRESULT(0);
            }
            WM_CLOSE
                if BUSY.get()
                    && !confirm(w.0 as usize, "仍有任务尚未完成。退出会中断翻译，是否退出？") =>
            {
                return LRESULT(0);
            }
            WM_DESTROY => {
                PostQuitMessage(0);
                return LRESULT(0);
            }
            _ => {}
        }
        DefWindowProcW(w, msg, wp, lp)
    }
}

/// State messages are complete snapshots. The dispatcher may run much faster
/// than WebView2 during a burst of task events or while native dialogs are
/// open. Replace only adjacent snapshots; never skip or reorder a reply.
#[derive(Clone)]
pub struct Output {
    pub id: usize,
    pending: Arc<Mutex<VecDeque<Value>>>,
}
impl Output {
    pub fn new(id: usize) -> Self {
        Self {
            id,
            pending: Default::default(),
        }
    }
    pub fn emit(&self, data: Value) {
        let mut pending = self.pending.lock().unwrap();
        let notify = pending.is_empty();
        if data["type"] == "state" && pending.back().is_some_and(|v| v["type"] == "state") {
            pending.pop_back();
        }
        pending.push_back(data);
        drop(pending);
        if notify && self.id != 0 {
            unsafe {
                let _ = PostMessageW(Some(hwnd(self.id)), WAKE, WPARAM(0), LPARAM(0));
            }
        }
    }
    pub fn take(&self) -> VecDeque<Value> {
        std::mem::take(&mut *self.pending.lock().unwrap())
    }
}

fn finish_update<T>(
    instance: OwnedHandle,
    pending: Option<T>,
    launch: impl FnOnce(T) -> Result<()>,
) -> Result<()> {
    // Inno Setup checks AppMutex immediately, even in silent mode.
    drop(instance);
    if let Some(update) = pending {
        launch(update)?;
    }
    Ok(())
}

pub fn run() -> Result<()> {
    let root = std::env::current_exe()?.parent().unwrap().to_owned();
    ensure!(resource(ENTRY).is_some(), "构建时缺少 EasyUI 资源。");
    let home = crate::backend::home(&root)?;
    unsafe {
        let mutex = CreateMutexW(
            None,
            false,
            w!("Global\\PDFMathTranslateNextSingleInstance"),
        )?;
        let existed = GetLastError() == ERROR_ALREADY_EXISTS;
        let mutex = OwnedHandle::from_raw_handle(mutex.0);
        ensure!(!existed, "PDFMathTranslate 已在运行，请切换到已有窗口。");
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
        let instance = HINSTANCE(GetModuleHandleW(None)?.0);
        let name = w!("PDFMathTranslateRust");
        let class = WNDCLASSW {
            hInstance: instance,
            lpszClassName: name,
            lpfnWndProc: Some(proc),
            hIcon: LoadIconW(Some(instance), PCWSTR(1 as _)).unwrap_or_default(),
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            ..Default::default()
        };
        ensure!(RegisterClassW(&class) != 0, "无法创建窗口");
        let dpi = GetDpiForSystem() as i32;
        let width = (1380 * dpi / 96).min(GetSystemMetrics(SM_CXSCREEN) * 95 / 100);
        let height = (920 * dpi / 96).min(GetSystemMetrics(SM_CYSCREEN) * 90 / 100);
        let window = CreateWindowExW(
            Default::default(),
            name,
            w!("PDFMathTranslate"),
            WS_OVERLAPPEDWINDOW,
            (GetSystemMetrics(SM_CXSCREEN) - width) / 2,
            (GetSystemMetrics(SM_CYSCREEN) - height) / 2,
            width,
            height,
            None,
            None,
            Some(instance),
            None,
        )?;
        let color = 0xfffffffeu32;
        let _ = DwmSetWindowAttribute(window, DWMWA_BORDER_COLOR, (&color as *const u32).cast(), 4);
        let (env, controller) = attach(window, &home.join("easyui-webview")).map_err(|_| {
            anyhow::anyhow!("无法加载 WebView2，请安装或修复 Microsoft Edge WebView2 Runtime。")
        })?;
        CONTROLLER.set(Some(controller.clone()));
        resize(window);
        controller.SetIsVisible(true)?;
        let view = controller.CoreWebView2()?;
        let (tx, rx) = tokio::sync::mpsc::channel(512);
        let updates = Output::new(window.0 as usize);
        let output = updates.clone();
        configure(window, &view, env, tx.clone())?;
        let (shutdown, stop) = tokio::sync::oneshot::channel();
        let worker = std::thread::spawn(move || {
            // ShellExecute and SHOpenFolderAndSelectItems run on the dispatcher thread.
            let initialized = CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_ok();
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap();
            let pending = runtime.block_on(crate::run(root, home, tx, rx, output, stop));
            if initialized {
                CoUninitialize();
            }
            pending
        });
        let _ = ShowWindow(window, SW_SHOW);
        let mut msg = MSG::default();
        let mut dark = false;
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            if msg.message == WAKE {
                for data in updates.take() {
                    if data["type"] == "quit" {
                        BUSY.set(false);
                        let _ = DestroyWindow(window);
                        break;
                    }
                    if data["type"] == "state" {
                        let state = &data["data"];
                        BUSY.set(
                            state["submitting"] == true
                                || crate::rows(&state["tasks"])
                                    .iter()
                                    .any(|t| t["terminal"] == false),
                        );
                        if dark != (state["dark"] == true) {
                            dark = !dark;
                            let value = dark as i32;
                            let _ = DwmSetWindowAttribute(
                                window,
                                DWMWA_USE_IMMERSIVE_DARK_MODE,
                                (&value as *const i32).cast(),
                                4,
                            );
                        }
                        // Progress events are snapshots. Keep just the latest
                        // until restore. Replies always complete their request.
                        if MINIMIZED.get() {
                            LAST_STATE.set(Some(data));
                            continue;
                        }
                    }
                    send_message(&view, data);
                }
            } else {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        let _ = shutdown.send(());
        CONTROLLER.set(None);
        let _ = controller.Close();
        let Ok(pending) = worker.join() else {
            bail!("翻译服务异常退出。");
        };
        finish_update(mutex, pending, crate::update::PendingUpdate::launch)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn installer_sees_instance_mutex_released_after_shutdown() -> anyhow::Result<()> {
        use super::*;
        let name = HSTRING::from(format!(
            "Local\\PDFMathTranslate-test-{}",
            uuid::Uuid::new_v4()
        ));
        let acquire = || -> anyhow::Result<(OwnedHandle, bool)> {
            unsafe {
                let handle = CreateMutexW(None, false, &name)?;
                let existed = GetLastError() == ERROR_ALREADY_EXISTS;
                Ok((OwnedHandle::from_raw_handle(handle.0), existed))
            }
        };
        let (instance, _) = acquire()?;
        assert!(acquire()?.1);
        let mut launched = false;
        finish_update(instance, Some(()), |()| {
            assert!(!acquire()?.1);
            launched = true;
            Ok(())
        })?;
        assert!(launched);
        finish_update(acquire()?.0, None::<()>, |()| panic!("unexpected install"))
    }

    #[test]
    fn state_queue_is_bounded_by_outstanding_replies() {
        let sender = super::Output::new(0);
        let receiver = sender.clone();
        for index in 0..1000 {
            sender.emit(serde_json::json!({"type":"state","index":index}));
            if index == 700 {
                sender.emit(serde_json::json!({"type":"reply","id":17}));
            }
        }
        let items = receiver.take();
        assert_eq!(items.len(), 3);
        assert_eq!(items[0]["index"], 700);
        assert_eq!(items[1]["id"], 17);
        assert_eq!(items[2]["index"], 999);
        assert!(receiver.take().is_empty());
    }

    #[test]
    fn resources_are_local_only() {
        assert!(super::local_resource(super::ENTRY));
        assert!(super::local_resource(
            "https://pdfmathtranslate.local/assets/app-mark.png"
        ));
        for url in [
            "https://pdfmathtranslate.local.evil/assets/a",
            "https://pdfmathtranslate.local/assets/../home",
            "https://pdfmathtranslate.local/assets/%2e%2e/x",
            "http://127.0.0.1/",
            "file:///d:/file",
        ] {
            assert!(!super::local_resource(url));
        }
    }
}
