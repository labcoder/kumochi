//! A separate zero-area window for the optional taskbar button. Nothing adopts or restyles
//! a framework window. Only the UI thread makes, answers and destroys this one.

use std::cell::Cell;
use std::sync::OnceLock;

use kumochi_protocol::constants::DISPLAY_NAME;
use kumochi_shell_core::platform::presence::{self, WindowError, struct_size};
use kumochi_shell_core::settings::TaskbarChoice;
use windows::Win32::Foundation::{E_FAIL, HINSTANCE, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, LoadIconW, MA_NOACTIVATE, RegisterClassExW,
    RegisterWindowMessageW, SC_CLOSE, SC_MAXIMIZE, SC_MINIMIZE, SC_MOVE, SC_RESTORE, SC_SIZE,
    SWP_NOACTIVATE, SWP_NOZORDER, SWP_SHOWWINDOW, SetWindowPos, WA_INACTIVE, WM_ACTIVATE, WM_CLOSE,
    WM_MOUSEACTIVATE, WM_NCCREATE, WM_NCDESTROY, WM_SYSCOMMAND, WNDCLASSEXW, WS_EX_APPWINDOW,
    WS_EX_NOACTIVATE, WS_POPUP, WS_SYSMENU,
};
use windows::core::{Error, HSTRING, PCWSTR, w};

use super::binding;
use crate::platform::shell::{NativeEvent, Pick, TaskbarAttempt, TaskbarRefresh};

thread_local! {
    static BUTTON: Button = Button::default();
}

pub(super) fn set(attempt: Option<TaskbarAttempt>) -> Result<(), WindowError> {
    let choice = attempt.map_or(TaskbarChoice::Hidden, |attempt| attempt.choice);
    BUTTON
        .try_with(|button| button.apply(Request::Set(choice, attempt), |op| button.perform(op)))
        .map_err(|_| WindowError::NotWin32)?
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Phase {
    #[default]
    Idle,
    Creating,
    Busy,
    Shown,
    Retry,
}

#[derive(Default)]
struct Button {
    window: Cell<Option<HWND>>,
    phase: Cell<Phase>,
    shown: Cell<Option<TaskbarAttempt>>,
}

#[derive(Clone, Copy)]
enum Request {
    Set(TaskbarChoice, Option<TaskbarAttempt>),
    Restart,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Op {
    Create,
    Show(HWND),
    Hide(HWND),
    Destroy(HWND),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Reply {
    Default,
    Consume,
    NoActivate,
    Pick(Pick),
    Restart,
}

impl Button {
    fn apply(
        &self,
        request: Request,
        mut perform: impl FnMut(Op) -> Result<(), WindowError>,
    ) -> Result<(), WindowError> {
        let phase = self.phase.get();
        if matches!(phase, Phase::Creating | Phase::Busy) {
            return Err(WindowError::NotWin32);
        }
        if let Request::Set(TaskbarChoice::Shown, attempt) = request
            && phase == Phase::Shown
            && self.window.get().is_some()
        {
            self.shown.set(attempt);
            return Ok(());
        }
        self.phase.set(Phase::Busy);
        let result = match request {
            Request::Set(TaskbarChoice::Hidden, _) => self.destroy(&mut perform),
            Request::Set(TaskbarChoice::Shown, _) => {
                let added = self.show(&mut perform);
                if added.is_err() {
                    self.destroy(&mut perform).and(added)
                } else {
                    added
                }
            }
            Request::Restart => self.refresh(&mut perform),
        };
        if let Request::Set(choice, attempt) = request {
            self.shown
                .set(attempt.filter(|_| choice == TaskbarChoice::Shown && result.is_ok()));
        }
        self.phase.set(match (request, &result) {
            (Request::Set(TaskbarChoice::Shown, _) | Request::Restart, Ok(())) => Phase::Shown,
            (Request::Restart, Err(_)) if self.window.get().is_some() => Phase::Retry,
            _ => Phase::Idle,
        });
        result
    }

    fn restarted(&self, perform: impl FnMut(Op) -> Result<(), WindowError>) -> Option<NativeEvent> {
        let shown = self.shown.get();
        let refresh = if self.apply(Request::Restart, perform).is_ok() {
            TaskbarRefresh::Restored
        } else {
            TaskbarRefresh::Refused
        };
        shown.map(|attempt| NativeEvent::TaskbarRefreshed(attempt, refresh))
    }

    fn show(
        &self,
        perform: &mut impl FnMut(Op) -> Result<(), WindowError>,
    ) -> Result<(), WindowError> {
        if self.window.get().is_none() {
            self.phase.set(Phase::Creating);
            let made = perform(Op::Create);
            self.phase.set(Phase::Busy);
            made?;
        }
        let hwnd = self.window.get().ok_or(WindowError::NotWin32)?;
        perform(Op::Show(hwnd))?;
        self.check(hwnd)
    }

    fn refresh(
        &self,
        perform: &mut impl FnMut(Op) -> Result<(), WindowError>,
    ) -> Result<(), WindowError> {
        let hwnd = self.window.get().ok_or(WindowError::NotWin32)?;
        perform(Op::Hide(hwnd))?;
        self.check(hwnd)?;
        self.show(perform)
    }

    fn destroy(
        &self,
        perform: &mut impl FnMut(Op) -> Result<(), WindowError>,
    ) -> Result<(), WindowError> {
        if let Some(hwnd) = self.window.get() {
            perform(Op::Destroy(hwnd))?;
            if self.window.get().is_some() {
                return Err(WindowError::NotWin32);
            }
        }
        Ok(())
    }

    fn check(&self, hwnd: HWND) -> Result<(), WindowError> {
        if self.window.get() == Some(hwnd) {
            Ok(())
        } else {
            Err(WindowError::NotWin32)
        }
    }

    fn message(&self, hwnd: HWND, id: u32, value: u32, restart: u32) -> Reply {
        let live = self.window.get() == Some(hwnd);
        let phase = self.phase.get();
        let pick = match id {
            WM_NCCREATE => {
                if phase != Phase::Creating {
                    return Reply::Consume;
                }
                self.window.set(Some(hwnd));
                self.phase.set(Phase::Busy);
                return Reply::Default;
            }
            WM_NCDESTROY => {
                if live {
                    self.window.set(None);
                    self.shown.set(None);
                }
                return Reply::Default;
            }
            WM_MOUSEACTIVATE => return Reply::NoActivate,
            WM_CLOSE => Pick::Quit,
            WM_ACTIVATE if value & 0xffff != WA_INACTIVE => Pick::Open,
            WM_SYSCOMMAND => match value & 0xfff0 {
                SC_CLOSE => Pick::Quit,
                SC_RESTORE | SC_MINIMIZE => Pick::Open,
                SC_SIZE | SC_MOVE | SC_MAXIMIZE => return Reply::Consume,
                _ => return Reply::Default,
            },
            _ if restart != 0 && id == restart => {
                return if live && matches!(phase, Phase::Shown | Phase::Retry) {
                    Reply::Restart
                } else {
                    Reply::Consume
                };
            }
            _ => return Reply::Default,
        };
        if live && phase == Phase::Shown {
            Reply::Pick(pick)
        } else {
            Reply::Consume
        }
    }

    fn dispatch(&self, hwnd: HWND, id: u32, value: u32) -> Option<LRESULT> {
        let restart = CLASS.get().map_or(0, |class| class.restart);
        match self.message(hwnd, id, value, restart) {
            Reply::Default => return None,
            Reply::Consume => {}
            Reply::NoActivate => return Some(LRESULT(isize::try_from(MA_NOACTIVATE).ok()?)),
            Reply::Pick(pick) => binding::tell(NativeEvent::Picked(pick)),
            Reply::Restart => {
                if let Some(outcome) = self.restarted(|op| self.perform(op)) {
                    binding::tell(outcome);
                }
            }
        }
        Some(LRESULT(0))
    }

    fn perform(&self, op: Op) -> Result<(), WindowError> {
        match op {
            Op::Create => self.check(create()?),
            Op::Show(hwnd) => {
                let flags = SWP_NOACTIVATE | SWP_NOZORDER | SWP_SHOWWINDOW;
                // SAFETY: the UI turn owns this live HWND and requests no owner or z-order change.
                unsafe { SetWindowPos(hwnd, None, 0, 0, 0, 0, flags) }?;
                self.check(hwnd)?;
                if !presence::shown(hwnd) {
                    return Err(Error::from_hresult(E_FAIL).into());
                }
                Ok(())
            }
            Op::Hide(hwnd) => Ok(presence::hide(hwnd)?),
            Op::Destroy(hwnd) => {
                // SAFETY: this thread owns the window until its matching WM_NCDESTROY.
                unsafe { DestroyWindow(hwnd) }?;
                Ok(())
            }
        }
    }
}

struct Class {
    atom: u16,
    restart: u32,
}

static CLASS: OnceLock<Class> = OnceLock::new();

fn register(instance: HINSTANCE) -> Result<&'static Class, WindowError> {
    if let Some(class) = CLASS.get() {
        return Ok(class);
    }
    // SAFETY: a fixed, terminated message name.
    let restart = unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) };
    if restart == 0 {
        return Err(Error::from_thread().into());
    }
    let resource = PCWSTR(std::ptr::without_provenance(1));
    // SAFETY: executable resource 1 is the shared app icon, never destroyed by this class.
    let icon = unsafe { LoadIconW(Some(instance), resource) }?;
    let class = WNDCLASSEXW {
        cbSize: struct_size::<WNDCLASSEXW>(),
        hInstance: instance,
        hIcon: icon,
        hIconSm: icon,
        lpfnWndProc: Some(procedure),
        lpszClassName: w!("ShellTaskbarButton"),
        ..WNDCLASSEXW::default()
    };
    // SAFETY: the class is valid for the call, its procedure and icon for the process.
    let atom = unsafe { RegisterClassExW(&raw const class) };
    if atom == 0 {
        return Err(Error::from_thread().into());
    }
    Ok(CLASS.get_or_init(|| Class { atom, restart }))
}

fn create() -> Result<HWND, WindowError> {
    // SAFETY: a query for this executable's module, which lives for the process.
    let instance = HINSTANCE::from(unsafe { GetModuleHandleW(PCWSTR::null()) }?);
    let class = register(instance)?;
    let name = PCWSTR(std::ptr::without_provenance(usize::from(class.atom)));
    let title = HSTRING::from(DISPLAY_NAME);
    // SAFETY: our registered atom, a title live through the call, no owner, menu or creation data.
    Ok(unsafe {
        CreateWindowExW(
            WS_EX_APPWINDOW | WS_EX_NOACTIVATE,
            name,
            &title,
            WS_POPUP | WS_SYSMENU,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(instance),
            None,
        )
    }?)
}

extern "system" fn procedure(hwnd: HWND, id: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let value = u32::try_from(wp.0 & 0xffff_ffff).unwrap_or_default();
    let reply = std::panic::catch_unwind(|| {
        BUTTON
            .try_with(|button| button.dispatch(hwnd, id, value))
            .unwrap_or_else(|_| Button::default().dispatch(hwnd, id, value))
    });
    match reply {
        Ok(Some(answer)) => answer,
        Err(_) => LRESULT(0),
        // SAFETY: passes the original, unhandled message back to Windows.
        Ok(None) => unsafe { DefWindowProcW(hwnd, id, wp, lp) },
    }
}

#[cfg(test)]
mod tests;
