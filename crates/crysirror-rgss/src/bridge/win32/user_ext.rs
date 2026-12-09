// SPDX-License-Identifier: MPL-2.0
//! The rest of USER32 over `crysirror_win32::user32`: window properties,
//! regions and layered windows, scroll bars, the caret, the clipboard,
//! menus beyond creation, message variants, keyboard layouts, hot keys,
//! raw input, WinEvents, display settings and monitors, DPI awareness,
//! window stations and desktops, and session queries. Drawing helpers live
//! in `user_draw.rs` and DDEML in `dde.rs`.
//!
//! Interfaces that only the Windows session processes (CSRSS, winlogon,
//! DWM, the shell and input services) may call fail with
//! ERROR_ACCESS_DENIED, as they do for an ordinary process; obsolete
//! 16-bit IME and internal loader entry points fail with
//! ERROR_CALL_NOT_IMPLEMENTED. The guest's clipboard is its own: the host
//! clipboard is not shared.
use super::{
    kernel::{R, encode, guest_alloc, put32, text, word},
    memory::{read_bytes, read_fixed, store},
    null, state,
    window::{self as win, put_point, put_rect, rect_at, signed, u},
};
use anyhow::{Result, bail};
use crysirror_ruby::{Value, Vm};
use crysirror_win32::{
    gdi::region::Region,
    process,
    user32::{
        self, Msg, keyboard, metrics,
        extra::{Caret, Deferred, DisplayMode, Layered, PropKey, RawDevice, ScrollInfo, WinEventHook, display_modes},
        wm,
    },
};

const INVALID_PARAMETER: u32 = 87;
const ACCESS_DENIED: u32 = 5;
const NOT_IMPLEMENTED: u32 = 120;
const NOT_SUPPORTED: u32 = 50;
const INVALID_HANDLE: u32 = 6;
const INSUFFICIENT_BUFFER: u32 = 122;
const CLIPBOARD_NOT_OPEN: u32 = 1418;

pub(super) const EXPORTS: &[&str] = &[
    // windows
    "SetParent", "GetWindowWord", "SetWindowWord", "GetClassWord", "SetClassWord", "GetWindowInfo", "GetTitleBarInfo",
    "GetWindowModuleFileName", "GetWindowModuleFileNameA", "GetWindowModuleFileNameW", "RealGetWindowClass",
    "RealGetWindowClassA", "RealGetWindowClassW", "InternalGetWindowText", "InternalGetWindowIcon", "IsZoomed",
    "IsWindowUnicode", "IsTopLevelWindow", "IsHungAppWindow", "CloseWindow", "OpenIcon", "ShowWindowAsync",
    "ShowOwnedPopups", "AnyPopup", "ArrangeIconicWindows", "CascadeWindows", "TileWindows", "CascadeChildWindows",
    "TileChildWindows", "SetWindowPlacement", "BeginDeferWindowPos", "DeferWindowPos", "DeferWindowPosAndBand",
    "EndDeferWindowPos", "EndDeferWindowPosEx", "SwitchToThisWindow", "AllowSetForegroundWindow",
    "LockSetForegroundWindow", "FlashWindow", "FlashWindowEx", "AnimateWindow", "GetWindowRgn", "SetWindowRgn",
    "GetWindowRgnBox", "GetWindowRgnEx", "SetWindowRgnEx", "SetLayeredWindowAttributes", "GetLayeredWindowAttributes",
    "UpdateLayeredWindow", "UpdateLayeredWindowIndirect", "SetWindowDisplayAffinity", "GetWindowDisplayAffinity",
    "SetWindowContextHelpId", "GetWindowContextHelpId", "GetTopLevelWindow", "GetWindowMinimizeRect",
    "LockWindowUpdate", "GetGUIThreadInfo", "GetAltTabInfo", "GetAltTabInfoA", "GetAltTabInfoW", "WindowFromDC",
    "WindowFromPhysicalPoint", "PhysicalToLogicalPoint", "LogicalToPhysicalPoint",
    "PhysicalToLogicalPointForPerMonitorDPI", "LogicalToPhysicalPointForPerMonitorDPI", "GetDCEx",
    "ExcludeUpdateRgn", "GetUpdateRgn", "ValidateRgn", "CalculatePopupWindowPosition", "GetShellWindow",
    "SetShellWindow", "SetShellWindowEx", "GetProgmanWindow", "SetProgmanWindow", "GetTaskmanWindow",
    "SetTaskmanWindow", "IsWindowArranged", "IsWindowInDestroy", "IsWindowRedirectedForPrint", "IsServerSideWindow",
    "GetWindowProcessHandle", "GhostWindowFromHungWindow", "HungWindowFromGhostWindow", "CreateWindowIndirect",
    "CreateWindowInBand", "CreateWindowInBandEx", "GetWindowBand", "SetWindowBand", "IsInDesktopWindowBand",
    "GetInternalWindowPos", "SetInternalWindowPos", "GetWindowFeedbackSetting", "SetWindowFeedbackSetting",
    "GetWindowCompositionAttribute", "SetWindowCompositionAttribute", "PrintWindow", "EnumDesktopWindows",
    "EnumPropsA", "EnumPropsW", "EnumPropsExA", "EnumPropsExW", "SetPropA", "SetPropW", "GetPropA", "GetPropW",
    "RemovePropA", "RemovePropW", "ShutdownBlockReasonCreate", "ShutdownBlockReasonDestroy",
    "ShutdownBlockReasonQuery", "EndTask", "GetClassInfoA", "GetClassInfoW", "GetClassInfoExA", "GetClassInfoExW",
    "OpenThreadDesktop",
    // MDI and dialogs
    "CreateMDIWindowA", "CreateMDIWindowW", "DefFrameProcA", "DefFrameProcW", "DefMDIChildProcA", "DefMDIChildProcW",
    "TranslateMDISysAccel", "CalcChildScroll", "ScrollChildren", "DefDlgProcA", "DefDlgProcW", "CreateDialogParamA",
    "CreateDialogParamW", "CreateDialogIndirectParamA", "CreateDialogIndirectParamW", "CreateDialogIndirectParamAorW",
    "DialogBoxIndirectParamAorW", "GetDialogBaseUnits", "MapDialogRect", "GetNextDlgTabItem", "GetNextDlgGroupItem",
    "DlgDirListA", "DlgDirListW", "DlgDirListComboBoxA", "DlgDirListComboBoxW", "DlgDirSelectExA", "DlgDirSelectExW",
    "DlgDirSelectComboBoxExA", "DlgDirSelectComboBoxExW", "GetListBoxInfo", "GetComboBoxInfo", "EditWndProc",
    "SetDialogDpiChangeBehavior", "GetDialogDpiChangeBehavior", "SetDialogControlDpiChangeBehavior",
    "GetDialogControlDpiChangeBehavior", "MessageBoxExA", "MessageBoxExW", "MessageBoxIndirectA",
    "MessageBoxIndirectW", "MessageBoxTimeoutA", "MessageBoxTimeoutW", "SoftModalMessageBox", "MB_GetString",
    // messages
    "SendMessageTimeoutA", "SendMessageTimeoutW", "SendNotifyMessageA", "SendNotifyMessageW", "SendMessageCallbackA",
    "SendMessageCallbackW", "ReplyMessage", "InSendMessage", "InSendMessageEx", "GetMessagePos", "GetMessageTime",
    "GetMessageExtraInfo", "SetMessageExtraInfo", "GetInputState", "WaitForInputIdle", "MsgWaitForMultipleObjectsEx",
    "BroadcastSystemMessage", "BroadcastSystemMessageA", "BroadcastSystemMessageW", "BroadcastSystemMessageExA",
    "BroadcastSystemMessageExW", "TranslateMessageEx", "CallMsgFilter", "CallMsgFilterA", "CallMsgFilterW",
    "IsWow64Message", "AttachThreadInput", "IsGUIThread", "GetSendMessageReceiver", "QuerySendMessage",
    "SetMessageQueue", "SetCoalescableTimer", "SetSystemTimer", "KillSystemTimer", "GetUnpredictedMessagePos",
    "GetCurrentInputMessageSource", "IsQueueAttached", "IsThreadMessageQueueAttached", "DefRawInputProc",
    "SetWinEventHook", "UnhookWinEvent", "NotifyWinEvent", "IsWinEventHookInstalled", "UnhookWindowsHook",
    "ChangeWindowMessageFilter", "ChangeWindowMessageFilterEx",
    // keyboard and mouse
    "ToAscii", "ToAsciiEx", "ToUnicode", "ToUnicodeEx", "VkKeyScanA", "VkKeyScanW", "VkKeyScanExA", "VkKeyScanExW",
    "OemKeyScan", "GetKeyboardLayoutNameA", "GetKeyboardLayoutNameW", "LoadKeyboardLayoutA", "LoadKeyboardLayoutW",
    "LoadKeyboardLayoutEx", "ActivateKeyboardLayout", "UnloadKeyboardLayout", "GetKBCodePage", "SetKeyboardState",
    "GetLastInputInfo", "BlockInput", "RegisterHotKey", "UnregisterHotKey", "GetDoubleClickTime",
    "SetDoubleClickTime", "SwapMouseButton", "GetMouseMovePointsEx", "DragDetect", "DragObject",
    "GetPhysicalCursorPos", "SetPhysicalCursorPos", "GetCursor", "GetCursorInfo", "SetSystemCursor",
    "ShowSystemCursor", "GetCursorFrameInfo", "SetCursorContents", "GetInputLocaleInfo",
    // raw input, pointer, touch, gestures, injection
    "RegisterRawInputDevices", "GetRegisteredRawInputDevices", "GetRawInputDeviceList", "GetRawInputDeviceInfoA",
    "GetRawInputDeviceInfoW", "GetRawInputData", "GetRawInputBuffer", "EnableMouseInPointer",
    "IsMouseInPointerEnabled", "GetPointerType", "GetPointerCursorId", "GetPointerInfo", "GetPointerInfoHistory",
    "GetPointerFrameInfo", "GetPointerFrameInfoHistory", "GetPointerTouchInfo", "GetPointerTouchInfoHistory",
    "GetPointerFrameTouchInfo", "GetPointerFrameTouchInfoHistory", "GetPointerPenInfo", "GetPointerPenInfoHistory",
    "GetPointerFramePenInfo", "GetPointerFramePenInfoHistory", "GetPointerDevices", "GetPointerDevice",
    "GetPointerDeviceProperties", "GetPointerDeviceRects", "GetPointerDeviceCursors", "GetPointerDeviceOrientation",
    "GetPointerInputTransform", "GetPointerFrameTimes", "GetPointerFrameArrivalTimes", "GetRawPointerDeviceData",
    "SkipPointerFrameMessages", "RegisterPointerDeviceNotifications", "RegisterPointerInputTarget",
    "RegisterPointerInputTargetEx", "UnregisterPointerInputTarget", "UnregisterPointerInputTargetEx",
    "RegisterTouchWindow", "UnregisterTouchWindow", "IsTouchWindow", "GetTouchInputInfo", "CloseTouchInputHandle",
    "GetGestureInfo", "CloseGestureInfoHandle", "GetGestureExtraArgs", "SetGestureConfig", "GetGestureConfig",
    "RegisterTouchHitTestingWindow", "EvaluateProximityToRect", "EvaluateProximityToPolygon",
    "PackTouchHitTestingProximityEvaluation", "InitializeTouchInjection", "InjectTouchInput",
    "InitializePointerDeviceInjection", "InitializePointerDeviceInjectionEx", "InjectPointerInput",
    "CreateSyntheticPointerDevice", "DestroySyntheticPointerDevice", "InjectSyntheticPointerInput",
    "InjectMouseInput", "InjectKeyboardInput", "InitializeInputDeviceInjection", "InjectDeviceInput",
    "InitializeGenericHidInjection", "InjectGenericHidInput", "RemoveInjectionDevice", "GetExtendedPointerDeviceProperty",
    "GetPointerDeviceInputSpace", "SetPointerDeviceInputSpace", "InputSpaceRegionFromPoint",
    // scroll bars and caret
    "SetScrollInfo", "GetScrollInfo", "SetScrollPos", "GetScrollPos", "SetScrollRange", "GetScrollRange",
    "ShowScrollBar", "EnableScrollBar", "GetScrollBarInfo", "CreateCaret", "DestroyCaret", "ShowCaret", "HideCaret",
    "SetCaretPos", "GetCaretPos", "SetCaretBlinkTime", "GetCaretBlinkTime",
    // clipboard
    "OpenClipboard", "CloseClipboard", "EmptyClipboard", "SetClipboardData", "GetClipboardData",
    "IsClipboardFormatAvailable", "CountClipboardFormats", "EnumClipboardFormats", "GetClipboardFormatNameA",
    "GetClipboardFormatNameW", "GetClipboardOwner", "GetOpenClipboardWindow", "GetClipboardSequenceNumber",
    "GetPriorityClipboardFormat", "GetUpdatedClipboardFormats", "SetClipboardViewer", "ChangeClipboardChain",
    "GetClipboardViewer", "AddClipboardFormatListener", "RemoveClipboardFormatListener",
    // menus
    "InsertMenuA", "InsertMenuW", "InsertMenuItemA", "InsertMenuItemW", "ModifyMenuA", "ModifyMenuW", "RemoveMenu",
    "ChangeMenuA", "ChangeMenuW", "GetMenuItemInfoA", "GetMenuItemInfoW", "GetMenuStringA", "GetMenuStringW",
    "SetMenuDefaultItem", "GetMenuDefaultItem", "CheckMenuRadioItem", "SetMenuInfo", "GetMenuInfo",
    "SetMenuItemBitmaps", "GetMenuCheckMarkDimensions", "HiliteMenuItem", "IsMenu", "MenuItemFromPoint",
    "GetMenuBarInfo", "TrackPopupMenu", "TrackPopupMenuEx", "EndMenu", "LoadMenuIndirectA", "LoadMenuIndirectW",
    "SetMenuContextHelpId", "GetMenuContextHelpId", "CalcMenuBar", "PaintMenuBar", "MenuWindowProcA",
    "MenuWindowProcW", "SetSystemMenu",
    // accelerators
    "CopyAcceleratorTableA", "CopyAcceleratorTableW", "CreateAcceleratorTableA", "CreateAcceleratorTableW",
    "DestroyAcceleratorTable",
    // display, monitors and DPI
    "ChangeDisplaySettingsA", "ChangeDisplaySettingsW", "ChangeDisplaySettingsExA", "ChangeDisplaySettingsExW",
    "EnumDisplaySettingsA", "EnumDisplaySettingsW", "EnumDisplaySettingsExA", "EnumDisplaySettingsExW",
    "EnumDisplayDevicesA", "EnumDisplayDevicesW", "EnumDisplayMonitors", "MonitorFromRect", "QueryDisplayConfig",
    "GetDisplayConfigBufferSizes", "DisplayConfigGetDeviceInfo", "DisplayConfigSetDeviceInfo", "SetDisplayConfig",
    "GetAutoRotationState", "GetDisplayAutoRotationPreferences", "SetDisplayAutoRotationPreferences",
    "GetDpiForWindow", "GetDpiForSystem", "GetSystemDpiForProcess", "GetSystemMetricsForDpi",
    "SystemParametersInfoForDpi", "AdjustWindowRectExForDpi", "SetProcessDPIAware", "IsProcessDPIAware",
    "SetProcessDpiAwarenessContext", "GetDpiAwarenessContextForProcess", "GetThreadDpiAwarenessContext",
    "SetThreadDpiAwarenessContext", "GetWindowDpiAwarenessContext", "AreDpiAwarenessContextsEqual",
    "IsValidDpiAwarenessContext", "GetAwarenessFromDpiAwarenessContext", "GetDpiFromDpiAwarenessContext",
    "EnableNonClientDpiScaling", "SetThreadDpiHostingBehavior", "GetThreadDpiHostingBehavior",
    "GetWindowDpiHostingBehavior", "GetProcessDpiAwarenessInternal", "SetProcessDpiAwarenessInternal",
    "GetDpiForMonitorInternal", "GetSysColors", "SetSysColors", "SetSysColorsTemp",
    // window stations and desktops
    "OpenDesktopA", "OpenDesktopW", "OpenInputDesktop", "CloseDesktop", "CreateDesktopA", "CreateDesktopW",
    "CreateDesktopExA", "CreateDesktopExW", "SwitchDesktop", "GetThreadDesktop", "SetThreadDesktop", "EnumDesktopsA",
    "EnumDesktopsW", "OpenWindowStationA", "OpenWindowStationW", "CreateWindowStationA", "CreateWindowStationW",
    "CloseWindowStation", "SetProcessWindowStation", "EnumWindowStationsA", "EnumWindowStationsW",
    "GetUserObjectSecurity", "SetUserObjectSecurity", "SetUserObjectInformationA", "SetUserObjectInformationW",
    "GetInputDesktop", "CheckDesktopByThreadId", "ResolveDesktopForWOW", "SwitchDesktopWithFade", "GetDesktopID",
    "IsThreadDesktopComposited",
    // session
    "ExitWindowsEx", "LockWorkStation", "GetGuiResources", "SetLastErrorEx", "SetDebugErrorLevel",
    "GetAppCompatFlags", "GetAppCompatFlags2", "IsProcess16Bit", "IsImmersiveProcess", "GetProcessUIContextInformation",
    "UserHandleGrantAccess", "RegisterDeviceNotificationA", "RegisterDeviceNotificationW",
    "UnregisterDeviceNotification", "RegisterPowerSettingNotification", "UnregisterPowerSettingNotification",
    "RegisterSuspendResumeNotification", "UnregisterSuspendResumeNotification", "RegisterShellHookWindow",
    "DeregisterShellHookWindow", "GetProcessDefaultLayout", "SetProcessDefaultLayout", "DisableProcessWindowsGhosting",
    "MessageBeep", "SoundSentry", "AllowForegroundActivation", "CheckDBCSEnabledExt", "IsSETEnabled",
    "RegisterForTooltipDismissNotification", "UserRealizePalette", "WINNLSEnableIME", "WINNLSGetEnableStatus",
    "WINNLSGetIMEHotkey", "IMPGetIMEA", "IMPGetIMEW", "IMPQueryIMEA", "IMPQueryIMEW", "IMPSetIMEA", "IMPSetIMEW",
    "SendIMEMessageExA", "SendIMEMessageExW", "wvsprintfA", "wvsprintfW", "CharNextA", "CharNextW", "CharNextExA",
    "CharPrevA", "CharPrevW", "CharPrevExA", "IsCharAlphaA", "IsCharAlphaW", "IsCharAlphaNumericA",
    "IsCharAlphaNumericW", "IsCharLowerA", "IsCharLowerW", "IsCharUpperA", "IsCharUpperW", "EqualRect", "OffsetRect",
    "SubtractRect", "UnionRect", "AlignRects", "PackDDElParam", "UnpackDDElParam", "FreeDDElParam", "ReuseDDElParam",
    "ImpersonateDdeClientWindow",
];

/// Privileged interfaces of the Windows session processes.
const PRIVILEGED: &[&str] = &[
    "CsrBroadcastSystemMessageExW", "RegisterLogonProcess", "RegisterSystemThread", "RegisterTasklist",
    "CreateSystemThreads", "SetLogonNotifyWindow", "RegisterSessionPort", "UnregisterSessionPort",
    "RegisterServicesProcess", "SetConsoleReserveKeys", "DeviceEventWorker", "ConsoleControl", "RegisterUserApiHook",
    "UnregisterUserApiHook", "RegisterMessagePumpHook", "UnregisterMessagePumpHook", "LockWindowStation",
    "UnlockWindowStation", "SetWindowStationUser", "CancelShutdown", "RecordShutdownReason",
    "DisplayExitWindowsWarnings", "BuildReasonArray", "DestroyReasons", "GetReasonTitleFromReasonCode",
    "ReasonCodeNeedsBugID", "ReasonCodeNeedsComment", "DwmGetDxRgn", "DwmGetDxSharedSurface",
    "DwmGetRemoteSessionOcclusionEvent", "DwmGetRemoteSessionOcclusionState", "DwmKernelShutdown",
    "DwmKernelStartup", "DwmLockScreenUpdates", "DwmStartRedirection", "DwmStopRedirection", "DwmValidateWindow",
    "SfmDxBindSwapChain", "SfmDxGetSwapChainStats", "SfmDxOpenSwapChain", "SfmDxQuerySwapChainBindingStatus",
    "SfmDxReleaseSwapChain", "SfmDxReportPendingBindingsToDwm", "SfmDxSetSwapChainBindingStatus",
    "SfmDxSetSwapChainStats", "CreateDCompositionHwndTarget", "DestroyDCompositionHwndTarget", "NotifyOverlayWindow",
    "RegisterGhostWindow", "RegisterFrostWindow", "FrostCrashedWindow", "RegisterBSDRWindow", "QueryBSDRWindow",
    "RIMAddInputObserver", "RIMAreSiblingDevices", "RIMDeviceIoControl", "RIMEnableMonitorMappingForDevice",
    "RIMFreeInputBuffer", "RIMGetDevicePreparsedData", "RIMGetDevicePreparsedDataLockfree", "RIMGetDeviceProperties",
    "RIMGetDevicePropertiesLockfree", "RIMGetPhysicalDeviceRect", "RIMGetSourceProcessId", "RIMObserveNextInput",
    "RIMOnPnpNotification", "RIMOnTimerNotification", "RIMQueryDevicePath", "RIMReadInput", "RIMRegisterForInput",
    "RIMRemoveInputObserver", "RIMSetExtendedDeviceProperty", "RIMSetTestModeStatus", "RIMUnregisterForInput",
    "RIMUpdateInputObserverRegistration", "MITGetCursorUpdateHandle", "MITSetForegroundRoutingInfo",
    "MITSetInputDelegationMode", "MITSetLastInputRecipient", "MITSynthesizeTouchInput", "DelegateInput",
    "UndelegateInput", "HandleDelegatedInput", "InitDManipHook", "RegisterDManipHook", "ReleaseDwmHitTestWaiters",
    "SetImmersiveBackgroundWindow", "SetCoreWindow", "SetAdditionalForegroundBoostProcesses",
    "SetProcessLaunchForegroundPolicy", "SetProcessRestrictionExemption", "SetThreadInputBlocked",
    "SetFeatureReportResponse", "GetMagnificationDesktopColorEffect", "GetMagnificationDesktopMagnification",
    "GetMagnificationDesktopSamplingMode", "GetMagnificationLensCtxInformation", "SetMagnificationDesktopColorEffect",
    "SetMagnificationDesktopMagnification", "SetMagnificationDesktopMagnifierOffsetsDWMUpdated",
    "SetMagnificationDesktopSamplingMode", "SetMagnificationLensCtxInformation", "ControlMagnification",
    "SetFullscreenMagnifierOffsetsDWMUpdated", "SetDesktopColorTransform", "UpdateDefaultDesktopThumbnail",
    "UpdateWindowInputSinkHints", "UpdateWindowTransform", "SetWindowCompositionTransition",
    "GetWindowCompositionInfo", "ShellMigrateWindow", "ShellSetWindowPos", "ShowStartGlass",
    "SignalRedirectionStartComplete", "WaitForRedirectionStartComplete", "GetShellChangeNotifyWindow",
    "SetShellChangeNotifyWindow", "RegisterErrorReportingDialog", "ReportInertia", "CheckProcessForClipboardAccess",
    "CheckProcessSession", "CheckWindowThreadDesktop", "GetClipboardAccessToken", "GetCIMSSM",
    "EnableSessionForMMCSS", "GetWinStationInfo", "SetDeskWallpaper", "LoadLocalFonts", "LoadRemoteFonts",
    "UpdatePerUserSystemParameters", "AddVisualIdentifier", "RemoveVisualIdentifier", "MapPointsByVisualIdentifier",
    "MapVisualRelativePoints", "EnableOneCoreTransformMode", "IsOneCoreTransformMode", "CheckBannedOneCoreTransformApi",
    "SetMirrorRendering", "DoSoundConnect", "DoSoundDisconnect", "Win32PoolAllocationStats",
];

/// Loader and IME-subsystem entry points with no caller-visible behavior.
const INTERNAL: &[&str] = &[
    "ClientThreadSetup", "CtxInitUser32", "InitializeLpkHooks", "InitializeWin32EntryTable",
    "UserClientDllInitialize", "UserRegisterWowHandlers", "User32InitializeImmEntryTable", "CliImmSetHotKey",
    "PrivateRegisterICSProc", "PrivateSetDbgTag", "PrivateSetRipFlags", "VRipOutput", "VTagOutput",
    "_UserTestTokenForInteractive", "UserLpkPSMTextOut", "UserLpkTabbedTextOut", "MBToWCSEx", "MBToWCSExt",
    "WCSToMBEx", "EnterReaderModeHelper", "InheritWindowMonitor", "PaintMonitor", "QueryUserCounters",
    "MakeThreadTSFEventAware", "RemoveThreadTSFEventAwareness", "IsThreadTSFEventAware",
];

pub(super) fn is_export(name: &str) -> bool {
    EXPORTS.contains(&name) || PRIVILEGED.contains(&name) || INTERNAL.contains(&name) || super::user_draw::EXPORTS.contains(&name)
}

fn w32(b: &[u8], i: usize) -> u32 {
    u32::from_le_bytes(b[i..i + 4].try_into().unwrap())
}
fn i32_at(b: &[u8], i: usize) -> i32 {
    w32(b, i) as i32
}
fn bytes_of(v: &[u32]) -> Vec<u8> {
    v.iter().flat_map(|x| x.to_le_bytes()).collect()
}
fn z(s: &str, wide: bool) -> Vec<u8> {
    let mut b = encode(s, wide);
    b.extend_from_slice(if wide { &[0, 0] } else { &[0] });
    b
}
/// Copy a string into a counted buffer: the characters copied, or the
/// length needed when `cap` is 0.
fn put_counted(vm: &mut Vm, p: Value, s: &str, cap: u32, wide: bool) -> R<u32> {
    let width = if wide { 2 } else { 1 };
    let mut b = encode(s, wide);
    if cap == 0 || null(p) {
        return Ok((b.len() / width) as u32);
    }
    b.truncate((cap as usize - 1) * width);
    let n = b.len() / width;
    b.extend_from_slice(&vec![0; width]);
    store(vm, p, &b).then_some(n as u32).ok_or(998)
}
fn now_ms(vm: &mut Vm) -> R<u64> {
    win::now(vm)
}
fn screen_dc_dpi() -> u32 {
    96
}

// ---- properties

fn prop_key(vm: &mut Vm, v: Value, wide: bool) -> R<PropKey> {
    match v {
        Value::Int(n) if (1..0x10000).contains(&n) => Ok(PropKey::Atom(n as u16)),
        _ => Ok(PropKey::Name(text(vm, v, wide)?)),
    }
}

// ---- scroll bars

/// SCROLLINFO from `p` applied to bar `bar` (0 horizontal, 1 vertical,
/// 2 control); returns the new position.
pub(super) fn set_scroll_info(vm: &mut Vm, h: u32, bar: usize, p: Value, mut info: ScrollInfo, _redraw: bool) -> R<u32> {
    let b = read_bytes(vm, p, 28)?;
    if w32(&b, 0) != 28 && w32(&b, 0) != 24 {
        return Err(INVALID_PARAMETER);
    }
    let mask = w32(&b, 4);
    if mask & 1 != 0 {
        info.min = i32_at(&b, 8);
        info.max = i32_at(&b, 12);
    }
    if mask & 2 != 0 {
        info.page = w32(&b, 16);
    }
    if mask & 4 != 0 {
        info.pos = i32_at(&b, 20);
    }
    info.clamp();
    let disable_no_scroll = mask & 8 != 0;
    let user = u(vm)?;
    let w = user.window_mut(h)?;
    if bar < 2 {
        // a bar without range hides itself unless SIF_DISABLENOSCROLL
        let needed = info.max > info.min && (info.page == 0 || (info.page as i32) <= info.max - info.min);
        info.shown = needed || disable_no_scroll || info.shown && mask & 1 == 0;
        let flag = if bar == 0 { 0x0010_0000 } else { 0x0020_0000 };
        if info.shown { w.style |= flag } else { w.style &= !flag }
    }
    w.ext.scroll[bar] = info;
    Ok(info.pos as u32)
}
pub(super) fn get_scroll_info(vm: &mut Vm, p: Value, info: ScrollInfo) -> R<u32> {
    let b = read_bytes(vm, p, 8)?;
    let mask = w32(&b, 4);
    if mask & 0x17 == 0 {
        return Err(INVALID_PARAMETER);
    }
    let mut out = read_bytes(vm, p, 28)?;
    let mut put = |at: usize, v: i32| out[at..at + 4].copy_from_slice(&v.to_le_bytes());
    if mask & 1 != 0 {
        put(8, info.min);
        put(12, info.max);
    }
    if mask & 2 != 0 {
        put(16, info.page as i32);
    }
    if mask & 4 != 0 {
        put(20, info.pos);
    }
    if mask & 0x10 != 0 {
        put(24, info.track);
    }
    store(vm, p, &out).then_some(1).ok_or(998)
}
/// SCROLLBARINFO for OBJID_HSCROLL (-6), OBJID_VSCROLL (-5) or OBJID_CLIENT
/// (-4, a scroll bar control).
pub(super) fn scroll_bar_info(vm: &mut Vm, h: u32, id: i32, p: Value) -> R<u32> {
    let bar = match id {
        -6 => 0,
        -5 => 1,
        -4 => 2,
        _ => return Err(INVALID_PARAMETER),
    };
    let b = read_bytes(vm, p, 4)?;
    if w32(&b, 0) != 60 {
        return Err(INVALID_PARAMETER);
    }
    let user = u(vm)?;
    let w = user.window(h)?.clone();
    let s = w.ext.scroll[bar];
    let o = user.client_origin(h)?;
    let c = user.client_rect(h)?;
    let size = 17;
    let rect = match bar {
        0 => [o[0], o[1] + c[3], o[0] + c[2], o[1] + c[3] + size],
        1 => [o[0] + c[2], o[1], o[0] + c[2] + size, o[1] + c[3]],
        _ => w.rect,
    };
    let vertical = bar == 1 || bar == 2 && w.style & 1 != 0;
    let length = if vertical { rect[3] - rect[1] } else { rect[2] - rect[0] };
    let track = (length - 2 * size).max(0);
    let range = (s.max - s.min + 1).max(1);
    let thumb = if s.page == 0 { size } else { (track * s.page as i32 / range).max(8) };
    let top = size + (track - thumb) * (s.pos - s.min) / (range - s.page as i32).max(1);
    let mut out = vec![0u8; 60];
    out[..4].copy_from_slice(&60u32.to_le_bytes());
    for (i, v) in [rect[0], rect[1], rect[2], rect[3], size, top, top + thumb, 0].iter().enumerate() {
        out[4 + i * 4..8 + i * 4].copy_from_slice(&v.to_le_bytes());
    }
    // STATE_SYSTEM_INVISIBLE 0x8000, UNAVAILABLE 1
    let state0 = if bar < 2 && !s.shown { 0x8000 } else if s.disabled == 3 { 1 } else { 0 };
    out[36..40].copy_from_slice(&(state0 as u32).to_le_bytes());
    store(vm, p, &out).then_some(1).ok_or(998)
}

// ---- clipboard

fn global_new(vm: &mut Vm, bytes: &[u8]) -> R<u32> {
    let b = state(vm).map_err(|_| 8u32)?;
    let h = b.win32_heaps.process(&mut b.win32_memory)?;
    let heap = b.win32_heaps.get(h)?;
    let g = b.win32_global.alloc(heap, &mut b.win32_memory, 0x2042, bytes.len().max(1) as u32, true)?;
    let p = b.win32_global.lock(heap, g)?;
    b.win32_memory.write(p, bytes).map_err(|_| 998u32)?;
    b.win32_global.unlock(heap, g)?;
    Ok(g)
}
fn global_bytes(vm: &mut Vm, g: u32) -> R<Vec<u8>> {
    let b = state(vm).map_err(|_| 8u32)?;
    let h = b.win32_heaps.process(&mut b.win32_memory)?;
    let heap = b.win32_heaps.get(h)?;
    let size = b.win32_global.size(heap, g)?;
    let p = b.win32_global.lock(heap, g)?;
    let mut out = vec![0u8; size as usize];
    let r = b.win32_memory.read(p, &mut out);
    b.win32_global.unlock(heap, g)?;
    r.map_err(|_| 998u32)?;
    Ok(out)
}
fn clip_text_of(bytes: &[u8], wide: bool) -> String {
    if wide {
        let u: Vec<u16> = bytes.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).take_while(|&w| w != 0).collect();
        String::from_utf16_lossy(&u)
    } else {
        let end = bytes.iter().position(|&c| c == 0).unwrap_or(bytes.len());
        String::from_utf16_lossy(&crysirror_win32::nls::cp932::decode(&bytes[..end]))
    }
}
/// Formats available, including the synthesized text conversions.
fn clip_formats(vm: &mut Vm) -> R<Vec<u32>> {
    let data = &u(vm)?.session.clipboard.data;
    let mut f: Vec<u32> = data.keys().copied().collect();
    let text = [1u32, 7, 13];
    if text.iter().any(|t| data.contains_key(t)) {
        for t in text {
            if !f.contains(&t) {
                f.push(t);
            }
        }
        if !f.contains(&16) {
            f.push(16); // CF_LOCALE
        }
    }
    if data.contains_key(&8) && !f.contains(&2) {
        f.push(2);
    }
    if data.contains_key(&2) && !f.contains(&8) {
        f.push(8);
    }
    Ok(f)
}
fn clip_changed(vm: &mut Vm) -> Result<()> {
    let s = &mut u(vm).map_err(|e| anyhow::anyhow!("{e}"))?.session.clipboard;
    s.sequence += 1;
    let (viewer, listeners) = (s.viewer, s.listeners.clone());
    for h in listeners {
        // WM_CLIPBOARDUPDATE
        let _ = u(vm).map(|x| x.post(Msg { hwnd: h, message: 0x31d, ..Default::default() }));
    }
    if viewer != 0 {
        win::send(vm, viewer, 0x308, 0, Value::Int(0), false)?.ok(); // WM_DRAWCLIPBOARD
    }
    Ok(())
}
pub(super) fn clipboard_set_text(vm: &mut Vm, owner: u32, s: &str) -> Result<()> {
    let bytes = z(s, true);
    let g = global_new(vm, &bytes).map_err(|e| anyhow::anyhow!("clipboard memory ({e})"))?;
    let c = &mut u(vm).map_err(|e| anyhow::anyhow!("{e}"))?.session.clipboard;
    c.data.clear();
    c.data.insert(13, g);
    c.owner = owner;
    clip_changed(vm)
}
pub(super) fn clipboard_text(vm: &mut Vm) -> Result<Option<String>> {
    let data = u(vm).map_err(|e| anyhow::anyhow!("{e}"))?.session.clipboard.data.clone();
    for (f, wide) in [(13, true), (1, false), (7, false)] {
        if let Some(&g) = data.get(&f) {
            let b = global_bytes(vm, g).map_err(|e| anyhow::anyhow!("clipboard memory ({e})"))?;
            return Ok(Some(clip_text_of(&b, wide)));
        }
    }
    Ok(None)
}

// ---- menus

/// MENUITEMINFO (44 or 48 bytes) applied to an item.
fn apply_item_info(vm: &mut Vm, info: Value, wide: bool, it: &mut user32::MenuItem) -> R<()> {
    let b = read_bytes(vm, info, 44)?;
    let size = w32(&b, 0);
    if size != 44 && size != 48 {
        return Err(INVALID_PARAMETER);
    }
    let b = if size == 48 { read_bytes(vm, info, 48)? } else { b };
    let mask = w32(&b, 4);
    // MIIM_TYPE (0x10) is MIIM_FTYPE | MIIM_STRING | MIIM_BITMAP of old
    if mask & 0x110 != 0 {
        it.flags = it.flags & !0x6b64 | w32(&b, 8) & 0x6b64;
    }
    if mask & 1 != 0 {
        it.flags = it.flags & !0x108b | w32(&b, 12) & 0x108b;
    }
    if mask & 2 != 0 {
        it.id = w32(&b, 16);
    }
    if mask & 4 != 0 {
        it.submenu = w32(&b, 20);
        if it.submenu != 0 { it.flags |= 0x10 } else { it.flags &= !0x10 }
    }
    if mask & 8 != 0 {
        it.bitmaps[0] = w32(&b, 24);
        it.bitmaps[1] = w32(&b, 28);
    }
    if mask & 0x20 != 0 {
        it.data = w32(&b, 32);
    }
    let string = mask & 0x40 != 0 || mask & 0x10 != 0 && w32(&b, 8) & 0x904 == 0;
    if string {
        let p = w32(&b, 36);
        it.text = if p == 0 { String::new() } else { text(vm, Value::Int(p.into()), wide)? };
    }
    if mask & 0x10 != 0 && w32(&b, 8) & 4 != 0 {
        it.bitmaps[2] = w32(&b, 36);
    }
    if mask & 0x80 != 0 && size == 48 {
        it.bitmaps[2] = w32(&b, 44);
    }
    Ok(())
}

fn menu_item_info_out(vm: &mut Vm, info: Value, wide: bool, it: &user32::MenuItem) -> R<()> {
    let mut b = read_bytes(vm, info, 44)?;
    let size = w32(&b, 0);
    if size != 44 && size != 48 {
        return Err(INVALID_PARAMETER);
    }
    if size == 48 {
        b = read_bytes(vm, info, 48)?;
    }
    let mask = w32(&b, 4);
    let mut put = |at: usize, v: u32| b[at..at + 4].copy_from_slice(&v.to_le_bytes());
    if mask & 0x110 != 0 {
        put(8, it.flags & 0x6b64);
    }
    if mask & 1 != 0 {
        put(12, it.flags & 0x108b);
    }
    if mask & 2 != 0 {
        put(16, it.id);
    }
    if mask & 4 != 0 {
        put(20, it.submenu);
    }
    if mask & 8 != 0 {
        put(24, it.bitmaps[0]);
        put(28, it.bitmaps[1]);
    }
    if mask & 0x20 != 0 {
        put(32, it.data);
    }
    if mask & 0x80 != 0 && size == 48 {
        put(44, it.bitmaps[2]);
    }
    let string = mask & 0x40 != 0 || mask & 0x10 != 0 && it.flags & 0x904 == 0;
    if string {
        let (p, cap) = (w32(&b, 36), w32(&b, 40));
        let n = encode(&it.text, wide).len() as u32 / if wide { 2 } else { 1 };
        if p != 0 && cap != 0 {
            let copied = put_counted(vm, Value::Int(p.into()), &it.text, cap, wide)?;
            b[40..44].copy_from_slice(&copied.to_le_bytes());
        } else {
            b[40..44].copy_from_slice(&n.to_le_bytes());
        }
    } else if mask & 0x10 != 0 && it.flags & 4 != 0 {
        b[36..40].copy_from_slice(&it.bitmaps[2].to_le_bytes());
    }
    store(vm, info, &b).then_some(()).ok_or(998)
}

/// Flatten a menu for the popup chooser: (label, command id) of enabled
/// command items, submenus as "parent > child".
fn menu_choices(user: &user32::User, m: u32, prefix: &str, out: &mut Vec<(String, u32)>) {
    let Some(menu) = user.menus.get(&m) else { return };
    for it in &menu.items {
        if it.flags & 0x800 != 0 {
            continue;
        }
        let label = format!("{prefix}{}", it.text.split('\t').next().unwrap_or("").replace("&&", "\u{1}").replace('&', "").replace('\u{1}', "&"));
        if it.submenu != 0 {
            menu_choices(user, it.submenu, &format!("{label} > "), out);
        } else if it.flags & 3 == 0 {
            out.push((label, it.id));
        }
    }
}

// ---- keyboard

fn key_state_bytes(vm: &mut Vm, p: Value) -> R<Vec<u8>> {
    if null(p) {
        let down = win::keys(vm).map_err(|_| 1235u32)?;
        let toggled = win::toggles(vm).map_err(|_| 1235u32)?;
        return Ok((0..256).map(|i| u8::from(down[i]) << 7 | u8::from(toggled[i])).collect());
    }
    read_bytes(vm, p, 256)
}

/// Key transitions and the pointer from the message pump: hot keys,
/// raw input and the last-input time.
pub(super) fn input(vm: &mut Vm, transitions: &[(u32, bool)], pointer: Option<[i32; 2]>, time: u32) -> Result<()> {
    let b = state(vm)?;
    let s = &mut b.win32_ui.user.session;
    let moved = pointer.is_some() && s.message_pos != pointer.unwrap_or_default();
    if !transitions.is_empty() || moved {
        s.last_input = time;
    }
    // raw mouse motion is relative to the previous pump, apart from DirectInput's reads
    let previous = s.message_pos;
    if let Some(p) = pointer {
        s.message_pos = p;
    }
    if transitions.is_empty() && !moved {
        return Ok(());
    }
    let down = win::keys(vm)?;
    let mods = u32::from(down[0x12]) | u32::from(down[0x11]) << 1 | u32::from(down[0x10]) << 2 | u32::from(down[0x5b] || down[0x5c]) << 3;
    let hotkeys: Vec<((u32, i32), (u32, u32))> = state(vm)?.win32_ui.user.session.hotkeys.iter().map(|(k, v)| (*k, *v)).collect();
    for &(vk, pressed) in transitions {
        if !pressed {
            continue;
        }
        for ((hwnd, id), (m, key)) in &hotkeys {
            if *key == vk && (m & 0xf) == mods {
                let msg = Msg { hwnd: *hwnd, message: 0x312, wparam: *id as u32, lparam: (vk << 16) | (m & 0xf), time, pt: pointer.unwrap_or_default() };
                let _ = state(vm)?.win32_ui.user.post(msg);
            }
        }
    }
    // WM_INPUT for registered raw input devices
    let devices = state(vm)?.win32_ui.user.session.raw_devices.clone();
    if devices.is_empty() {
        return Ok(());
    }
    let keyboard = devices.iter().find(|d| d.page == 1 && d.usage == 6 && d.flags & 1 == 0);
    let mouse = devices.iter().find(|d| d.page == 1 && d.usage == 2 && d.flags & 1 == 0);
    let focus = state(vm)?.win32_ui.user.active;
    let mut records = Vec::new();
    for &(vk, pressed) in transitions {
        if matches!(vk, 1 | 2 | 4) {
            if let Some(d) = mouse {
                let flag = match (vk, pressed) { (1, true) => 1, (1, false) => 2, (2, true) => 4, (2, false) => 8, (4, true) => 0x10, _ => 0x20 };
                records.push((d.target, raw_mouse(0, 0, flag)));
            }
        } else if let Some(d) = keyboard {
            let scan = keyboard::map_virtual_key(vk, 4);
            let msg = if pressed { wm::KEYDOWN } else { wm::KEYUP };
            records.push((d.target, raw_keyboard(scan, vk, msg, pressed)));
        }
    }
    if moved && let Some(d) = mouse && let Some(p) = pointer {
        records.push((d.target, raw_mouse(p[0] - previous[0], p[1] - previous[1], 0)));
    }
    for (target, data) in records {
        let ui = &mut state(vm)?.win32_ui;
        ui.raw_next = ui.raw_next.wrapping_add(1).max(1);
        let handle = 0x0070_0000 | (ui.raw_next & 0xffff);
        ui.raw_inputs.insert(handle, data);
        while ui.raw_inputs.len() > 256 {
            let first = *ui.raw_inputs.keys().next().unwrap();
            ui.raw_inputs.remove(&first);
        }
        let hwnd = if target != 0 { target } else { focus };
        let _ = ui.user.post(Msg { hwnd, message: 0xff, wparam: 0, lparam: handle, time, pt: pointer.unwrap_or_default() });
    }
    Ok(())
}
const RAW_KEYBOARD: u32 = 0x0001_0001;
const RAW_MOUSE: u32 = 0x0001_0003;
fn raw_header(kind: u32, size: u32, device: u32) -> Vec<u8> {
    bytes_of(&[kind, size, device, 0])
}
fn raw_mouse(dx: i32, dy: i32, buttons: u32) -> Vec<u8> {
    // RAWMOUSE: usFlags, (pad), usButtonFlags/usButtonData, ulRawButtons, lLastX, lLastY, ulExtraInformation
    let mut b = raw_header(0, 40, RAW_MOUSE);
    b.extend_from_slice(&0u16.to_le_bytes());
    b.extend_from_slice(&0u16.to_le_bytes());
    b.extend_from_slice(&(buttons as u16).to_le_bytes());
    b.extend_from_slice(&0u16.to_le_bytes());
    b.extend_from_slice(&0u32.to_le_bytes());
    b.extend_from_slice(&dx.to_le_bytes());
    b.extend_from_slice(&dy.to_le_bytes());
    b.extend_from_slice(&0u32.to_le_bytes());
    b
}
fn raw_keyboard(scan: u32, vk: u32, msg: u32, pressed: bool) -> Vec<u8> {
    // RAWKEYBOARD: MakeCode, Flags (RI_KEY_BREAK 1, RI_KEY_E0 2), Reserved, VKey, Message, ExtraInformation
    let mut b = raw_header(1, 32, RAW_KEYBOARD);
    b.extend_from_slice(&((scan & 0xff) as u16).to_le_bytes());
    let flags = u16::from(!pressed) | if scan & 0xe000 != 0 { 2 } else { 0 };
    b.extend_from_slice(&flags.to_le_bytes());
    b.extend_from_slice(&0u16.to_le_bytes());
    b.extend_from_slice(&(vk as u16).to_le_bytes());
    b.extend_from_slice(&msg.to_le_bytes());
    b.extend_from_slice(&0u32.to_le_bytes());
    b
}

// ---- display

fn devmode(mode: DisplayMode, wide: bool, size: usize) -> Vec<u8> {
    let o = if wide { 32 } else { 0 };
    let mut b = vec![0u8; size];
    let name = encode("\\\\.\\DISPLAY1", wide);
    b[..name.len()].copy_from_slice(&name);
    b[32 + o..34 + o].copy_from_slice(&0x0401u16.to_le_bytes());
    b[36 + o..38 + o].copy_from_slice(&(size as u16).to_le_bytes());
    // DM_BITSPERPEL|DM_PELSWIDTH|DM_PELSHEIGHT|DM_DISPLAYFLAGS|DM_DISPLAYFREQUENCY|DM_POSITION|DM_DISPLAYORIENTATION
    b[40 + o..44 + o].copy_from_slice(&0x005c_00a0u32.to_le_bytes());
    let f = 104 + 2 * o;
    for (i, v) in [mode.bpp, mode.width, mode.height, 0, mode.frequency].iter().enumerate() {
        if f + i * 4 + 4 <= size {
            b[f + i * 4..f + i * 4 + 4].copy_from_slice(&v.to_le_bytes());
        }
    }
    b
}
fn read_devmode(vm: &mut Vm, p: Value, wide: bool) -> R<(u32, [u32; 4])> {
    let o = if wide { 32 } else { 0 };
    let head = read_bytes(vm, p, 44 + o)?;
    let size = u32::from(u16::from_le_bytes([head[36 + o], head[37 + o]])) as usize;
    if size < 124 + 2 * o {
        return Err(INVALID_PARAMETER);
    }
    let b = read_bytes(vm, p, 124 + 2 * o)?;
    let f = 104 + 2 * o;
    Ok((w32(&b, 40 + o), [w32(&b, f), w32(&b, f + 4), w32(&b, f + 8), w32(&b, f + 16)]))
}
fn host_mode(vm: &mut Vm) -> R<DisplayMode> {
    let s = u(vm)?;
    Ok(DisplayMode { width: s.screen[0], height: s.screen[1], bpp: 32, frequency: 60 })
}

// ---- arrangement

/// Cascade (0), tile vertically (1), horizontally (2) or arrange icons (3)
/// within `rect` (the parent client area by default); returns the count.
pub(super) fn arrange(vm: &mut Vm, parent: u32, list: &[u32], kind: u32, rect: Option<[i32; 4]>) -> u32 {
    let Ok(user) = u(vm) else { return 0 };
    let area = rect.unwrap_or_else(|| if parent == 0 || parent == user32::DESKTOP { user.work } else { user.client_rect(parent).unwrap_or([0; 4]) });
    let windows: Vec<u32> = list.iter().copied().filter(|&h| user.window(h).is_ok_and(|w| w.style & metrics::WS_VISIBLE != 0 && (kind == 3) == (w.style & metrics::WS_MINIMIZE != 0))).collect();
    let n = windows.len() as i32;
    if n == 0 {
        return 0;
    }
    let (aw, ah) = (area[2] - area[0], area[3] - area[1]);
    for (i, &h) in windows.iter().rev().enumerate() {
        let i = i as i32;
        let r = match kind {
            0 => {
                let step = metrics::CAPTION + metrics::SIZE_FRAME;
                [area[0] + i * step, area[1] + i * step, aw * 3 / 4, ah * 3 / 4]
            }
            1 | 2 => {
                let cols = (f64::from(n).sqrt().ceil() as i32).max(1);
                let rows = (n + cols - 1) / cols;
                let (c, r) = if kind == 1 { (i % cols, i / cols) } else { (i / rows, i % rows) };
                let (cw, rh) = if kind == 1 { (aw / cols, ah / rows) } else { (aw / ((n + rows - 1) / rows), ah / rows) };
                [area[0] + c * cw, area[1] + r * rh, cw, rh]
            }
            _ => [area[0] + i * 160, area[3] - 24, 160, 24],
        };
        let _ = user.set_pos(h, Some([r[0], r[1]]), Some([r[2], r[3]]), None);
    }
    n as u32
}

pub(super) fn mdi_create(vm: &mut Vm, client: u32, class: u32, title: u32, inst: u32, r: [i32; 4], style: u32, param: u32, wide: bool) -> Result<R<u32>> {
    let class_v = Value::Int(class.into());
    let key = match win::class_key(vm, class_v, wide) {
        Ok(k) => k,
        Err(e) => return Ok(Err(e)),
    };
    let title_s = if title == 0 { String::new() } else { text(vm, Value::Int(title.into()), wide).unwrap_or_default() };
    // MDI children: WS_CHILD|WS_CLIPSIBLINGS|WS_CLIPCHILDREN|WS_SYSMENU|WS_CAPTION|WS_THICKFRAME|WS_MINIMIZEBOX|WS_MAXIMIZEBOX
    let style = style | 0x4000_0000 | 0x04ce_0000;
    let cw = i32::MIN;
    let area = u(vm).and_then(|x| x.client_rect(client)).unwrap_or([0; 4]);
    let count = u(vm).map(|x| x.z_order(client).len() as i32).unwrap_or(0);
    let step = metrics::CAPTION + metrics::SIZE_FRAME;
    let rect = [
        if r[0] == cw { count * step } else { r[0] },
        if r[1] == cw { count * step } else { r[1] },
        if r[2] == cw { area[2] * 3 / 4 } else { r[2] },
        if r[3] == cw { area[3] * 3 / 4 } else { r[3] },
    ];
    let first_id = u(vm).ok().and_then(|x| x.window(client).ok().map(|w| w.ext.control.mdi_menu.1)).unwrap_or(0);
    let h = match u(vm).and_then(|x| x.create_window(0x40, &key, &title_s, style | metrics::WS_VISIBLE, rect, client, first_id + count as u32, inst)) {
        Ok(h) => h,
        Err(e) => return Ok(Err(e)),
    };
    if let Ok(w) = u(vm).and_then(|x| x.window_mut(h)) {
        w.ext.unicode = wide;
    }
    // lpCreateParams of an MDI child is its MDICREATESTRUCT
    let mdi = bytes_of(&[class, title, inst, rect[0] as u32, rect[1] as u32, rect[2] as u32, rect[3] as u32, style, param]);
    let mdi_ptr = match guest_alloc(vm, &mdi) {
        Ok(p) => p,
        Err(e) => return Ok(Err(e)),
    };
    let r = win::creation_messages(vm, h, &title_s, class_v, Value::Int(mdi_ptr.into()), wide);
    if r.is_err() {
        return Ok(r);
    }
    if let Ok(c) = u(vm).and_then(|x| x.window_mut(client)) {
        c.ext.control.mdi_active = h;
    }
    Ok(Ok(h))
}

/// File names for DlgDirList / LB_DIR / CB_DIR: DDL_DIRECTORY lists
/// "[dir]", DDL_DRIVES "[-c-]", DDL_EXCLUSIVE keeps only those kinds.
pub(super) fn dir_entries(vm: &mut Vm, attr: u32, spec: Value, wide: bool) -> R<Vec<String>> {
    let pattern = if null(spec) { "*.*".to_owned() } else { text(vm, spec, wide)? };
    let mut out = Vec::new();
    let exclusive = attr & 0x8000 != 0;
    let b = state(vm).map_err(|_| 8u32)?;
    let storage = b.assets.storage.clone();
    let first = b.win32_files.find_first(storage.as_ref(), &pattern, true);
    if let Ok((handle, mut record)) = first {
        loop {
            let attrs = w32(&record, 0);
            let name_units: Vec<u16> = record[44..44 + 520].chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).take_while(|&w| w != 0).collect();
            let name = String::from_utf16_lossy(&name_units);
            let dir = attrs & 0x10 != 0;
            if dir && attr & 0x10 != 0 && name != "." {
                out.push(format!("[{name}]"));
            } else if !dir && !exclusive {
                out.push(name);
            }
            let b = state(vm).map_err(|_| 8u32)?;
            match b.win32_files.find_next(storage.as_ref(), handle, true) {
                Ok(r) => record = r,
                Err(_) => break,
            }
        }
        let _ = state(vm).map_err(|_| 8u32)?.win32_files.find_close(handle);
    }
    if attr & 0x4000 != 0 {
        out.push("[-c-]".into());
    }
    Ok(out)
}

/// CharUpper/CharLower and their Buff and wide forms.
pub(super) fn char_case(vm: &mut Vm, name: &str, args: &[Value]) -> R<u32> {
    let upper = name.contains("Upper");
    let wide = name.ends_with('W');
    let convert = |units: &[u16]| -> Vec<u16> {
        let s = String::from_utf16_lossy(units);
        let t = if upper { s.to_uppercase() } else { s.to_lowercase() };
        let v: Vec<u16> = t.encode_utf16().collect();
        if v.len() == units.len() { v } else { units.to_vec() }
    };
    match args {
        [s] if !name.contains("Buff") => {
            if let Value::Int(n) = s
                && (0..0x10000).contains(n)
            {
                if wide {
                    return Ok(u32::from(convert(&[*n as u16])[0]));
                }
                let c = *n as u8;
                return Ok(u32::from(if upper { c.to_ascii_uppercase() } else { c.to_ascii_lowercase() }));
            }
            let n = super::memory::length(vm, *s, wide).map_err(|_| 998u32)? as usize;
            let bytes = read_bytes(vm, *s, n * if wide { 2 } else { 1 })?;
            let out = case_bytes(&bytes, wide, &convert);
            store(vm, *s, &out).then_some(super::dword(*s).unwrap_or(1)).ok_or(998)
        }
        [s, n] => {
            let n = word(*n)? as usize;
            let bytes = read_bytes(vm, *s, n * if wide { 2 } else { 1 })?;
            let out = case_bytes(&bytes, wide, &convert);
            store(vm, *s, &out).then_some(n as u32).ok_or(998)
        }
        _ => Err(INVALID_PARAMETER),
    }
}
fn case_bytes(bytes: &[u8], wide: bool, convert: &dyn Fn(&[u16]) -> Vec<u16>) -> Vec<u8> {
    if wide {
        let units: Vec<u16> = bytes.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
        convert(&units).iter().flat_map(|w| w.to_le_bytes()).collect()
    } else {
        let units = crysirror_win32::nls::cp932::decode(bytes);
        let out = crysirror_win32::nls::cp932::encode(&convert(&units));
        if out.len() == bytes.len() { out } else { bytes.to_vec() }
    }
}

/// OEM (code page 932, the same as ANSI here) and wide conversions.
pub(super) fn oem(vm: &mut Vm, name: &str, args: &[Value]) -> R<u32> {
    let to_oem = name.starts_with("CharToOem");
    let wide = name.ends_with('W');
    let counted = name.contains("Buff");
    let (src, dst, n) = match args {
        [s, d] => (*s, *d, None),
        [s, d, n] => (*s, *d, Some(word(*n)? as usize)),
        _ => return Err(INVALID_PARAMETER),
    };
    let _ = counted;
    // the wide side: source for CharToOemW, destination for OemToCharW
    let wide_src = wide && to_oem;
    let units: Vec<u16> = match n {
        Some(n) => {
            let b = read_bytes(vm, src, n * if wide_src { 2 } else { 1 })?;
            if wide_src { b.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect() } else { crysirror_win32::nls::cp932::decode(&b) }
        }
        None => super::memory::units(vm, src, wide_src).ok_or(998u32)?,
    };
    let wide_dst = wide && !to_oem;
    let mut out: Vec<u8> = if wide_dst { units.iter().flat_map(|w| w.to_le_bytes()).collect() } else { crysirror_win32::nls::cp932::encode(&units) };
    if n.is_none() {
        out.extend_from_slice(if wide_dst { &[0, 0] } else { &[0] });
    }
    store(vm, dst, &out).then_some(1).ok_or(998)
}

/// Guest callbacks and blocking calls run before the generic route.
fn early(vm: &mut Vm, name: &str, args: &[Value], wide: bool) -> Result<Option<u32>> {
    let w = |i: usize| args.get(i).and_then(|v| super::dword(*v)).unwrap_or(0);
    Ok(Some(match name {
        "EnumPropsA" | "EnumPropsW" | "EnumPropsExA" | "EnumPropsExW" => {
            let (h, callback, lparam) = (w(0), w(1), w(2));
            let ex = name.contains("Ex");
            let props = match u(vm).and_then(|x| x.window(h).map(|w| w.ext.props.clone())) {
                Ok(p) => p,
                Err(_) => return Ok(Some(u32::MAX)),
            };
            if props.is_empty() {
                return Ok(Some(u32::MAX));
            }
            let mut last = u32::MAX;
            for (key, data) in props {
                let s = match &key {
                    PropKey::Atom(a) => u32::from(*a),
                    PropKey::Name(n) => guest_alloc(vm, &z(n, wide)).map_err(|e| anyhow::anyhow!("property name ({e})"))?,
                };
                let call = if ex { vec![h, s, data, lparam] } else { vec![h, s, data] };
                last = super::guest::call(vm, callback, &call)?;
                if last == 0 {
                    break;
                }
            }
            last
        }
        "EnumDisplayMonitors" => {
            let (hdc, clip, callback, lparam) = (w(0), args.get(1).copied().unwrap_or(Value::Nil), w(2), w(3));
            let screen = u(vm).map(|x| x.screen).unwrap_or([1920, 1080]);
            let mut r = [0, 0, screen[0] as i32, screen[1] as i32];
            if hdc != 0 && let Ok(dc) = state(vm)?.win32_ui.gdi.dc(hdc).cloned() && let crysirror_win32::gdi::Target::Window(hw) = dc.target {
                let o = u(vm).and_then(|x| x.client_origin(hw)).unwrap_or([0, 0]);
                r = [r[0] - o[0], r[1] - o[1], r[2] - o[0], r[3] - o[1]];
            }
            if !null(clip) {
                let c = rect_at(vm, clip).map_err(|e| anyhow::anyhow!("clip rect ({e})"))?;
                r = [r[0].max(c[0]), r[1].max(c[1]), r[2].min(c[2]), r[3].min(c[3])];
                if r[2] <= r[0] || r[3] <= r[1] {
                    return Ok(Some(1));
                }
            }
            let rp = guest_alloc(vm, &bytes_of(&r.map(|v| v as u32))).map_err(|e| anyhow::anyhow!("monitor rect ({e})"))?;
            super::guest::call(vm, callback, &[0x0001_0001, hdc, rp, lparam])?;
            1
        }
        "EnumDesktopsA" | "EnumDesktopsW" | "EnumWindowStationsA" | "EnumWindowStationsW" => {
            let desktops = name.starts_with("EnumDesktops");
            let (callback, lparam) = if desktops { (w(1), w(2)) } else { (w(0), w(1)) };
            let names: Vec<String> = {
                let s = &u(vm).map_err(|e| anyhow::anyhow!("{e}"))?.session;
                if desktops { s.desktops.values().cloned().collect() } else { s.stations.values().cloned().collect() }
            };
            let mut r = 1;
            for n in names {
                let p = guest_alloc(vm, &z(&n, wide)).map_err(|e| anyhow::anyhow!("desktop name ({e})"))?;
                r = super::guest::call(vm, callback, &[p, lparam])?;
                if r == 0 {
                    break;
                }
            }
            r
        }
        "EnumDesktopWindows" => {
            let (callback, lparam) = (w(1), w(2));
            let list = u(vm).map(|x| x.z_order(0)).unwrap_or_default();
            for h in list {
                if !u(vm).is_ok_and(|x| x.windows.contains_key(&h)) {
                    continue;
                }
                if super::guest::call(vm, callback, &[h, lparam])? == 0 {
                    return Ok(Some(0));
                }
            }
            1
        }
        "CreateDialogParamA" | "CreateDialogParamW" | "CreateDialogIndirectParamA" | "CreateDialogIndirectParamW" | "CreateDialogIndirectParamAorW" => {
            let a = |i: usize| args.get(i).copied().unwrap_or(Value::Int(0));
            let n = if name.ends_with("AorW") { if w(5) != 0 { "CreateDialogIndirectParamW" } else { "CreateDialogIndirectParamA" } } else { name };
            super::dialog::create(vm, n, a(0), a(1), a(2), a(3), a(4))?
        }
        "DialogBoxIndirectParamAorW" => {
            let a = |i: usize| args.get(i).copied().unwrap_or(Value::Int(0));
            let n = if w(5) != 0 { "DialogBoxIndirectParamW" } else { "DialogBoxIndirectParamA" };
            super::dialog::run(vm, n, a(0), a(1), a(2), a(3), a(4))?
        }
        "MessageBoxExA" | "MessageBoxExW" | "MessageBoxTimeoutA" | "MessageBoxTimeoutW" | "MessageBoxIndirectA" | "MessageBoxIndirectW" => {
            let (msg, caption, kind) = if name.starts_with("MessageBoxIndirect") {
                // MSGBOXPARAMS: cbSize, hwndOwner, hInstance, lpszText, lpszCaption, dwStyle, ...
                let b = read_bytes(vm, args[0], 40).map_err(|e| anyhow::anyhow!("MSGBOXPARAMS ({e})"))?;
                (Value::Int(w32(&b, 12).into()), Value::Int(w32(&b, 16).into()), w32(&b, 20))
            } else {
                (args[1], args[2], w(3))
            };
            let m = if null(msg) { String::new() } else { text(vm, msg, wide).unwrap_or_default() };
            let c = if null(caption) { "エラー".into() } else { text(vm, caption, wide).unwrap_or_default() };
            win::message_box(vm, &m, &c, kind)?
        }
        "TrackPopupMenu" | "TrackPopupMenuEx" => {
            let (m, flags) = (w(0), w(1));
            let owner = if name == "TrackPopupMenu" { w(5) } else { w(4) };
            let mut choices = Vec::new();
            menu_choices(&state(vm)?.win32_ui.user, m, "", &mut choices);
            if !state(vm)?.win32_ui.user.menus.contains_key(&m) {
                state(vm)?.wininet.set_last_error(1401);
                return Ok(Some(0));
            }
            // WM_INITMENUPOPUP to the owner first
            if owner != 0 {
                win::send(vm, owner, 0x117, m, Value::Int(0), wide)?.ok();
            }
            let text = choices.iter().map(|c| c.0.clone()).collect::<Vec<_>>().join("\n");
            let chosen = popup_choice(vm, &choices, &text)?;
            if flags & 0x100 != 0 {
                chosen
            } else {
                if chosen != 0 && flags & 0x80 == 0 && owner != 0 {
                    let _ = u(vm).map(|x| x.post(Msg { hwnd: owner, message: wm::COMMAND, wparam: chosen & 0xffff, ..Default::default() }));
                }
                1
            }
        }
        "SendMessageTimeoutA" | "SendMessageTimeoutW" | "SendNotifyMessageA" | "SendNotifyMessageW" | "SendMessageCallbackA" | "SendMessageCallbackW" => {
            let (h, m, wp, lp) = (w(0), w(1), w(2), args.get(3).copied().unwrap_or(Value::Int(0)));
            let r = win::send(vm, h, m, wp, lp, wide)?;
            let result = match r {
                Ok(v) => v,
                Err(e) => {
                    state(vm)?.wininet.set_last_error(e);
                    return Ok(Some(0));
                }
            };
            if name.starts_with("SendMessageTimeout") {
                put32(vm, args.get(6).copied().unwrap_or(Value::Nil), result).ok();
            }
            if name.starts_with("SendMessageCallback") && w(4) != 0 {
                // the callback runs once the message is processed
                super::guest::call(vm, w(4), &[h, m, w(5), result])?;
            }
            1
        }
        "BroadcastSystemMessage" | "BroadcastSystemMessageA" | "BroadcastSystemMessageW" | "BroadcastSystemMessageExA" | "BroadcastSystemMessageExW" => {
            // BSM_APPLICATIONS reaches this process's top-level windows
            let (flags, recipients, m, wp, lp) = (w(0), args.get(1).copied().unwrap_or(Value::Nil), w(2), w(3), w(4));
            let tops = u(vm).map(|x| x.z_order(0)).unwrap_or_default();
            for h in tops {
                if flags & 0x10 != 0 {
                    let _ = u(vm).map(|x| x.post(Msg { hwnd: h, message: m, wparam: wp, lparam: lp, ..Default::default() }));
                } else {
                    win::send(vm, h, m, wp, Value::Int(lp.into()), name.ends_with('W'))?.ok();
                }
            }
            if !null(recipients) {
                put32(vm, recipients, 8).ok(); // BSM_APPLICATIONS
            }
            1
        }
        "CallMsgFilter" | "CallMsgFilterA" | "CallMsgFilterW" => {
            // WH_SYSMSGFILTER (6) then WH_MSGFILTER (-1)
            let (msg, code) = (w(0), w(1));
            if win::call_hooks(vm, 6, code, 0, msg, 0)? || win::call_hooks(vm, -1, code, 0, msg, 0)? { 1 } else { 0 }
        }
        "SetWinEventHook" => {
            let (min, max, _module, proc_, pid, tid, flags) = (w(0), w(1), w(2), w(3), w(4), w(5), w(6));
            if proc_ == 0 || min > max {
                state(vm)?.wininet.set_last_error(INVALID_PARAMETER);
                return Ok(Some(0));
            }
            let s = &mut u(vm).map_err(|e| anyhow::anyhow!("{e}"))?.session;
            let handle = s.handle(0x0007_0000);
            s.win_events.push(WinEventHook { handle, min, max, proc_, process: pid, thread: tid, flags });
            handle
        }
        "NotifyWinEvent" => {
            let (event, h, object, child) = (w(0), w(1), w(2), w(3));
            let hooks = u(vm).map(|x| x.session.win_events.clone()).unwrap_or_default();
            let time = now_ms(vm).unwrap_or(0) as u32;
            for k in hooks {
                // WINEVENT_SKIPOWNPROCESS 2 excludes this process's own events
                if (k.min..=k.max).contains(&event) && k.flags & 2 == 0 && (k.process == 0 || k.process == process::PROCESS_ID) {
                    super::guest::call(vm, k.proc_, &[k.handle, event, h, object, child, process::THREAD_ID, time])?;
                }
            }
            0
        }
        "DefDlgProcA" | "DefDlgProcW" => {
            let (h, m, wp, lp) = (w(0), w(1), w(2), args.get(3).copied().unwrap_or(Value::Int(0)));
            let dlgproc = u(vm).ok().and_then(|x| x.window(h).ok().map(|w| w32(&w.extra, 4))).unwrap_or(0);
            if dlgproc != 0 && super::guest::call(vm, dlgproc, &[h, m, wp, super::dword(lp).unwrap_or(0)])? != 0 {
                // DWLP_MSGRESULT
                return Ok(Some(u(vm).ok().and_then(|x| x.window(h).ok().map(|w| w32(&w.extra, 0))).unwrap_or(1)));
            }
            match m {
                wm::CLOSE => {
                    // a dialog closes through IDCANCEL
                    win::send(vm, h, wm::COMMAND, 2, Value::Int(0), wide)?.ok();
                    0
                }
                _ => win::default_message(vm, h, m, wp, lp, wide)?.unwrap_or(0),
            }
        }
        "DefFrameProcA" | "DefFrameProcW" => {
            let (h, client, m, wp, lp) = (w(0), w(1), w(2), w(3), args.get(4).copied().unwrap_or(Value::Int(0)));
            match m {
                wm::COMMAND if client != 0 => {
                    let first = u(vm).ok().and_then(|x| x.window(client).ok().map(|w| w.ext.control.mdi_menu.1)).unwrap_or(0);
                    let children = u(vm).map(|x| x.z_order(client)).unwrap_or_default();
                    let id = wp & 0xffff;
                    if first != 0 && id >= first && ((id - first) as usize) < children.len() {
                        win::send(vm, client, 0x222, children[(id - first) as usize], Value::Int(0), wide)?.ok();
                        return Ok(Some(0));
                    }
                    win::default_message(vm, h, m, wp, lp, wide)?.unwrap_or(0)
                }
                wm::SIZE if client != 0 => {
                    let c = u(vm).and_then(|x| x.client_rect(h)).unwrap_or([0; 4]);
                    let _ = u(vm).map(|x| x.set_pos(client, Some([0, 0]), Some([c[2], c[3]]), None));
                    0
                }
                wm::SETFOCUS if client != 0 => {
                    if let Ok(x) = u(vm) {
                        x.focus = client;
                    }
                    0
                }
                _ => win::default_message(vm, h, m, wp, lp, wide)?.unwrap_or(0),
            }
        }
        "DefMDIChildProcA" | "DefMDIChildProcW" => {
            let (h, m, wp, lp) = (w(0), w(1), w(2), args.get(3).copied().unwrap_or(Value::Int(0)));
            let client = u(vm).map(|x| x.window(h).map(|w| w.parent).unwrap_or(0)).unwrap_or(0);
            match m {
                // WM_CHILDACTIVATE, WM_SETFOCUS activate the child
                0x22 | wm::SETFOCUS if client != 0 => {
                    win::send(vm, client, 0x222, h, Value::Int(0), wide)?.ok();
                    0
                }
                wm::CLOSE if client != 0 => {
                    win::send(vm, client, 0x221, h, Value::Int(0), wide)?.ok();
                    0
                }
                wm::SYSCOMMAND if wp & 0xfff0 == 0xf030 && client != 0 => {
                    win::send(vm, client, 0x225, h, Value::Int(0), wide)?.ok();
                    0
                }
                _ => win::default_message(vm, h, m, wp, lp, wide)?.unwrap_or(0),
            }
        }
        "CreateMDIWindowA" | "CreateMDIWindowW" => {
            let (class, title, style, x, y, cw, ch, client, inst, lp) = (w(0), w(1), w(2), w(3), w(4), w(5), w(6), w(7), w(8), w(9));
            match mdi_create(vm, client, class, title, inst, [x as i32, y as i32, cw as i32, ch as i32], style, lp, wide)? {
                Ok(h) => h,
                Err(e) => {
                    state(vm)?.wininet.set_last_error(e);
                    0
                }
            }
        }
        "CreateWindowIndirect" | "CreateWindowInBand" | "CreateWindowInBandEx" => {
            // CREATESTRUCT order for CreateWindowIndirect; band variants
            // take CreateWindowEx arguments plus a z-band
            let call: Vec<Value> = if name == "CreateWindowIndirect" {
                let b = read_bytes(vm, args[0], 48).map_err(|e| anyhow::anyhow!("CREATESTRUCT ({e})"))?;
                let f = |i: usize| Value::Int(w32(&b, i * 4).into());
                vec![f(11), f(10), f(9), f(8), f(7), f(6), f(5), f(4), f(3), f(2), f(1), f(0)]
            } else {
                let band = w(12);
                if band > 1 {
                    state(vm)?.wininet.set_last_error(ACCESS_DENIED);
                    return Ok(Some(0));
                }
                args[..12].to_vec()
            };
            let form = vm.str_new(b"l");
            let n = if name == "CreateWindowIndirect" || wide { "CreateWindowExW" } else { "CreateWindowExA" };
            let r = win::invoke(vm, n, form, &call)?;
            super::dword(r).unwrap_or(0)
        }
        "DragDetect" => {
            // tracks the mouse until the button is released or it leaves the drag rectangle
            let (h, pt) = (w(0), [w(1) as i32, w(2) as i32]);
            let _ = h;
            let start = if args.len() >= 3 { pt } else { win::cursor_screen(vm).unwrap_or([0, 0]) };
            loop {
                win::pump(vm)?;
                let down = win::keys(vm)?;
                if !down[1] {
                    break 0;
                }
                let p = win::cursor_screen(vm).unwrap_or(start);
                if (p[0] - start[0]).abs() > 2 || (p[1] - start[1]).abs() > 2 {
                    break 1;
                }
                state(vm)?.exchange(crate::Event::Slice)?;
            }
        }
        "WaitForInputIdle" => 0,
        "MsgWaitForMultipleObjectsEx" => {
            // (count, handles, timeout, wake mask, flags): MWMO_WAITALL 1
            let form = vm.str_new(b"l");
            let call = [args[0], args[1], Value::Int(i64::from(w(4) & 1)), args[2], args[3]];
            let r = win::invoke(vm, "MsgWaitForMultipleObjects", form, &call)?;
            super::dword(r).unwrap_or(u32::MAX)
        }
        "EndTask" => {
            let (h, _shutdown, force) = (w(0), w(1), w(2));
            if force != 0 {
                let form = vm.str_new(b"l");
                win::invoke(vm, "DestroyWindow", form, &[Value::Int(h.into())])?;
            } else {
                win::send(vm, h, wm::CLOSE, 0, Value::Int(0), false)?.ok();
            }
            1
        }
        "ExitWindowsEx" => {
            // EWX_LOGOFF (0) ends the session's applications, this one too;
            // shutdown and restart need SE_SHUTDOWN_NAME, which is not held
            if w(0) & 0xf == 0 {
                return super::kernel::exit_process(vm, 0).map(|_| Some(1));
            }
            state(vm)?.wininet.set_last_error(1314);
            0
        }
        "GrayStringA" | "GrayStringW" | "DrawStateA" | "DrawStateW" => return Ok(None),
        _ => return Ok(None),
    }))
}

/// A popup menu shown as a shared modal chooser; 0 when dismissed.
fn popup_choice(vm: &mut Vm, choices: &[(String, u32)], _text: &str) -> Result<u32> {
    if choices.is_empty() {
        return Ok(0);
    }
    let b = state(vm)?;
    b.win32_ui.dialogs += 1;
    let id = 61_000 + b.win32_ui.dialogs % 4000;
    let mut list: Vec<_> = choices.iter().map(|(l, i)| serde_json::json!({"id": i, "label": l})).collect();
    list.push(serde_json::json!({"id": 0, "label": "キャンセル"}));
    b.exchange(crate::Event::Ui(vec![serde_json::json!({"op":"open_dialog","dialog":{
        "id":id,"title":"","message":"","buttons":list,"default":choices[0].1,"cancel":0,"font":"default","text_size":18}})]))?;
    loop {
        let (reply, result) = std::sync::mpsc::sync_channel(1);
        state(vm)?.exchange(crate::Event::UiEvents(id, reply))?;
        for event in result.recv()? {
            if event["kind"] == "dialog_result" && event["widget"]["id"].as_u64() == Some(u64::from(id)) {
                return Ok(event["value"].as_f64().unwrap_or(0.) as u32);
            }
        }
    }
}

pub(super) fn invoke(vm: &mut Vm, name: &str, form: Value, args: &[Value]) -> Result<Value> {
    let wide = name.ends_with('W') || name.ends_with("WEx");
    win::sync(vm)?;
    if let Some(r) = early(vm, name, args, wide)? {
        win::flush(vm)?;
        let signed_form = vm.str_bytes(form).is_some_and(|r| r.eq_ignore_ascii_case(b"i"));
        return Ok(Value::Int(if signed_form { i64::from(r as i32) } else { i64::from(r) }));
    }
    if super::user_draw::EXPORTS.contains(&name) {
        return super::user_draw::invoke(vm, name, form, args);
    }
    let run = |vm: &mut Vm| -> R<u32> {
        if PRIVILEGED.contains(&name) {
            return Err(ACCESS_DENIED);
        }
        if INTERNAL.contains(&name) {
            return Err(NOT_IMPLEMENTED);
        }
        run(vm, name, args, wide)
    };
    let result = run(vm);
    win::flush(vm)?;
    let b = state(vm)?;
    let n = match result {
        Ok(n) => n,
        Err(user32::NEEDS_GUEST_CODE) => bail!("{name} needs a guest window procedure"),
        Err(code) => {
            b.wininet.set_last_error(code);
            failure(name)
        }
    };
    let signed_form = vm.str_bytes(form).is_some_and(|r| r.eq_ignore_ascii_case(b"i"));
    Ok(Value::Int(if signed_form { i64::from(n as i32) } else { i64::from(n) }))
}

/// The documented failure value of exports that do not fail with 0.
fn failure(name: &str) -> u32 {
    match name {
        "GetMenuDefaultItem" | "MenuItemFromPoint" | "GetMenuContextHelpId" | "GetPriorityClipboardFormat" | "GetMenuStringA" | "GetMenuStringW" => {
            if name.starts_with("GetMenuString") { 0 } else { u32::MAX }
        }
        "ChangeDisplaySettingsA" | "ChangeDisplaySettingsW" | "ChangeDisplaySettingsExA" | "ChangeDisplaySettingsExW" => (-5i32) as u32,
        "VkKeyScanA" | "VkKeyScanW" | "VkKeyScanExA" | "VkKeyScanExW" | "OemKeyScan" => u32::MAX,
        "GetRawInputData" | "GetRawInputBuffer" | "GetRawInputDeviceList" | "GetRawInputDeviceInfoA" | "GetRawInputDeviceInfoW" | "GetRegisteredRawInputDevices" | "GetMouseMovePointsEx" => u32::MAX,
        "QueryDisplayConfig" | "GetDisplayConfigBufferSizes" | "DisplayConfigGetDeviceInfo" | "DisplayConfigSetDeviceInfo" | "SetDisplayConfig" => INVALID_PARAMETER,
        _ => 0,
    }
}

#[allow(clippy::too_many_lines)]
fn run(vm: &mut Vm, name: &str, args: &[Value], wide: bool) -> R<u32> {
    match (name, args) {
        // ---- windows
        ("SetParent", [h, p]) => {
            let (h, p) = (word(*h)?, word(*p)?);
            let p = if p == user32::DESKTOP { 0 } else { p };
            let user = u(vm)?;
            if p != 0 && (p == h || user.is_child(h, p)) {
                return Err(INVALID_PARAMETER);
            }
            if p != 0 {
                user.window(p)?;
            }
            let w = user.window(h)?.clone();
            let old = if w.parent != 0 { w.parent } else { user32::DESKTOP };
            // the window keeps its position relative to the new parent's client area
            let old_origin = user.client_origin(w.parent)?;
            let rel = [w.rect[0] - old_origin[0], w.rect[1] - old_origin[1]];
            {
                let x = user.window_mut(h)?;
                x.parent = p;
                if p != 0 { x.style |= metrics::WS_CHILD } else { x.style &= !metrics::WS_CHILD }
            }
            user.set_pos(h, Some(rel), None, None)?;
            user.raise(h);
            Ok(old)
        }
        ("GetWindowWord" | "GetClassWord", [h, i]) => {
            let (h, i) = (word(*h)?, signed(*i)?);
            let user = u(vm)?;
            let extra = if name == "GetWindowWord" { user.window(h)?.extra.clone() } else { user.class_of(h)?.extra.clone() };
            match i {
                -32 if name == "GetClassWord" => Ok(u32::from(user.class_of(h)?.atom)),
                i if i >= 0 && (i as usize) + 2 <= extra.len() => Ok(u32::from(u16::from_le_bytes([extra[i as usize], extra[i as usize + 1]]))),
                _ => Err(1413),
            }
        }
        ("SetWindowWord" | "SetClassWord", [h, i, v]) => {
            let (h, i, v) = (word(*h)?, signed(*i)?, word(*v)? as u16);
            let user = u(vm)?;
            let atom = user.window(h)?.class;
            let extra = if name == "SetWindowWord" { &mut user.window_mut(h)?.extra } else { &mut user.classes.get_mut(&atom).ok_or(1400u32)?.extra };
            if i < 0 || i as usize + 2 > extra.len() {
                return Err(1413);
            }
            let old = u16::from_le_bytes([extra[i as usize], extra[i as usize + 1]]);
            extra[i as usize..i as usize + 2].copy_from_slice(&v.to_le_bytes());
            Ok(u32::from(old))
        }
        ("GetWindowInfo", [h, p]) => {
            let h = word(*h)?;
            let user = u(vm)?;
            let w = user.window(h)?.clone();
            let o = user.client_origin(h)?;
            let c = user.client_rect(h)?;
            let class = user.class_of(h)?.atom;
            let f = metrics::frame(w.style, w.ex_style, false);
            let active = u32::from(user.active == h);
            let mut b = bytes_of(&[60]);
            for v in [w.rect[0], w.rect[1], w.rect[2], w.rect[3], o[0], o[1], o[0] + c[2], o[1] + c[3]] {
                b.extend_from_slice(&v.to_le_bytes());
            }
            b.extend(bytes_of(&[w.style, w.ex_style, active, f[0] as u32, f[3] as u32]));
            b.extend_from_slice(&class.to_le_bytes());
            b.extend_from_slice(&0x0500u16.to_le_bytes());
            store(vm, *p, &b).then_some(1).ok_or(998)
        }
        ("GetTitleBarInfo", [h, p]) => {
            let h = word(*h)?;
            let w = u(vm)?.window(h)?.clone();
            let f = metrics::frame(w.style, w.ex_style, false);
            let mut b = bytes_of(&[44]);
            for v in [w.rect[0] + f[0], w.rect[1] + f[0], w.rect[2] - f[2], w.rect[1] + f[1]] {
                b.extend_from_slice(&v.to_le_bytes());
            }
            // title bar, reserved, minimize, maximize, help, close
            let caption = w.style & metrics::WS_CAPTION == metrics::WS_CAPTION;
            let st = |shown: bool| if shown { 0 } else { 0x8000u32 };
            b.extend(bytes_of(&[st(caption), 0, st(w.style & 0x2_0000 != 0), st(w.style & 0x1_0000 != 0), 0x8000, st(w.style & 0x8_0000 != 0)]));
            store(vm, *p, &b).then_some(1).ok_or(998)
        }
        ("GetWindowModuleFileName" | "GetWindowModuleFileNameA" | "GetWindowModuleFileNameW", [h, buf, cap]) => {
            let inst = u(vm)?.window(word(*h)?)?.instance;
            let path = {
                let b = state(vm).map_err(|_| 8u32)?;
                let p = b.kernel.process();
                p.module_file_name(inst).or_else(|_| p.module_file_name(process::IMAGE_BASE)).unwrap_or_default()
            };
            put_counted(vm, *buf, &path, word(*cap)?, wide && name.ends_with('W'))
        }
        ("RealGetWindowClass" | "RealGetWindowClassA" | "RealGetWindowClassW", [h, buf, cap]) => {
            let name_ = u(vm)?.class_of(word(*h)?)?.name.clone();
            put_counted(vm, *buf, &name_, word(*cap)?, name.ends_with('W'))
        }
        ("InternalGetWindowText", [h, buf, cap]) => {
            let t = u(vm)?.window(word(*h)?)?.text.clone();
            put_counted(vm, *buf, &t, word(*cap)?, true)
        }
        ("InternalGetWindowIcon", [h, kind]) => {
            let w = u(vm)?.window(word(*h)?)?.clone();
            let icon = w.icons[(word(*kind)? as usize).min(1)];
            Ok(if icon != 0 { icon } else { u(vm)?.class_of(word(*h)?)?.icon })
        }
        ("IsZoomed", [h]) => Ok(u32::from(u(vm)?.window(word(*h)?).is_ok_and(|w| w.maximized && w.style & metrics::WS_MINIMIZE == 0))),
        ("IsWindowUnicode", [h]) => Ok(u32::from(u(vm)?.window(word(*h)?).is_ok_and(|w| w.ext.unicode))),
        ("IsTopLevelWindow", [h]) => Ok(u32::from(u(vm)?.window(word(*h)?).is_ok_and(|w| w.parent == 0))),
        ("IsHungAppWindow" | "IsWindowArranged" | "IsWindowRedirectedForPrint" | "IsServerSideWindow" | "GhostWindowFromHungWindow" | "HungWindowFromGhostWindow", [h]) => {
            u(vm)?.window(word(*h)?)?;
            Ok(0)
        }
        ("IsWindowInDestroy", [h]) => Ok(u32::from(u(vm)?.window(word(*h)?)?.ext.destroying)),
        ("GetWindowProcessHandle", [h, _access]) => {
            u(vm)?.window(word(*h)?)?;
            Ok(0xffff_ffff) // the current-process pseudo handle
        }
        ("CloseWindow", [h]) => u(vm)?.show(word(*h)?, 6).map(|_| 1),
        ("OpenIcon", [h]) => u(vm)?.show(word(*h)?, 9).map(|_| 1),
        ("ShowWindowAsync", [h, cmd]) => u(vm)?.show(word(*h)?, word(*cmd)?).map(|_| 1),
        ("ShowOwnedPopups", [h, show]) => {
            let (h, show) = (word(*h)?, word(*show)? != 0);
            let user = u(vm)?;
            user.window(h)?;
            let owned: Vec<u32> = user.windows.iter().filter(|(_, w)| w.owner == h && w.style & 0x8000_0000 != 0).map(|(&k, _)| k).collect();
            for o in owned {
                user.show(o, if show { 4 } else { 0 })?;
            }
            Ok(1)
        }
        ("AnyPopup", []) => {
            let user = u(vm)?;
            Ok(u32::from(user.windows.values().any(|w| w.parent == 0 && w.owner != 0 && w.style & metrics::WS_VISIBLE != 0)))
        }
        ("ArrangeIconicWindows", [h]) => {
            let h = word(*h)?;
            let list = u(vm)?.z_order(if h == user32::DESKTOP { 0 } else { h });
            let n = arrange(vm, h, &list, 3, None);
            Ok(if n == 0 { 0 } else { 24 })
        }
        ("CascadeWindows" | "TileWindows", [parent, how, rect, count, kids]) => {
            let (parent, how, count) = (word(*parent)?, word(*how)?, word(*count)?);
            let rect = if null(*rect) { None } else { Some(rect_at(vm, *rect)?) };
            let list: Vec<u32> = if count > 0 && !null(*kids) {
                read_bytes(vm, *kids, count as usize * 4)?.chunks_exact(4).map(|c| u32::from_le_bytes(c.try_into().unwrap())).collect()
            } else {
                u(vm)?.z_order(if parent == user32::DESKTOP { 0 } else { parent })
            };
            let kind = if name == "CascadeWindows" { 0 } else if how & 1 != 0 { 2 } else { 1 };
            Ok(arrange(vm, parent, &list, kind, rect))
        }
        ("CascadeChildWindows" | "TileChildWindows", [parent, how]) => {
            let (parent, how) = (word(*parent)?, word(*how)?);
            let list = u(vm)?.z_order(parent);
            let kind = if name == "CascadeChildWindows" { 0 } else if how & 1 != 0 { 2 } else { 1 };
            Ok(u32::from(arrange(vm, parent, &list, kind, None) > 0))
        }
        ("SetWindowPlacement" | "SetInternalWindowPos", _) => {
            let (h, cmd, rect) = if name == "SetWindowPlacement" {
                let b = read_bytes(vm, args[1], 44)?;
                if w32(&b, 0) != 44 {
                    return Err(INVALID_PARAMETER);
                }
                (word(args[0])?, w32(&b, 8), [i32_at(&b, 28), i32_at(&b, 32), i32_at(&b, 36), i32_at(&b, 40)])
            } else {
                let r = if null(args[2]) { None } else { Some(rect_at(vm, args[2])?) };
                let h = word(args[0])?;
                (h, word(args[1])?, r.unwrap_or(u(vm)?.window(h)?.normal))
            };
            let user = u(vm)?;
            let parent = user.window(h)?.parent;
            let origin = user.client_origin(parent)?;
            let _ = origin;
            user.window_mut(h)?.normal = rect;
            if !matches!(cmd, 2 | 3 | 6 | 7 | 11) {
                user.set_pos(h, Some([rect[0], rect[1]]), Some([rect[2] - rect[0], rect[3] - rect[1]]), None)?;
            }
            user.show(h, cmd)?;
            Ok(1)
        }
        ("GetInternalWindowPos", [h, rect, pt]) => {
            let w = u(vm)?.window(word(*h)?)?.clone();
            if !null(*rect) {
                put_rect(vm, *rect, w.normal)?;
            }
            if !null(*pt) {
                put_point(vm, *pt, [-1, -1])?;
            }
            Ok(if w.style & metrics::WS_MINIMIZE != 0 { 2 } else if w.maximized { 3 } else { 1 })
        }
        ("BeginDeferWindowPos", [n]) => {
            if signed(*n)? < 0 {
                return Err(INVALID_PARAMETER);
            }
            let s = &mut u(vm)?.session;
            let h = s.handle(0x0008_0000);
            s.deferred.insert(h, Vec::new());
            Ok(h)
        }
        ("DeferWindowPos" | "DeferWindowPosAndBand", [d, h, after, x, y, cx, cy, flags, ..]) => {
            let (d, h) = (word(*d)?, word(*h)?);
            u(vm)?.window(h)?;
            let entry = Deferred { hwnd: h, after: word(*after)?, rect: [signed(*x)?, signed(*y)?, signed(*cx)?, signed(*cy)?], flags: word(*flags)? };
            let list = u(vm)?.session.deferred.get_mut(&d).ok_or(INVALID_HANDLE)?;
            match list.iter_mut().find(|e| e.hwnd == h) {
                Some(e) => *e = entry,
                None => list.push(entry),
            }
            Ok(d)
        }
        ("EndDeferWindowPos" | "EndDeferWindowPosEx", [d, ..]) => {
            let list = u(vm)?.session.deferred.remove(&word(*d)?).ok_or(INVALID_HANDLE)?;
            for e in list {
                let a: Vec<Value> = [e.hwnd, e.after, e.rect[0] as u32, e.rect[1] as u32, e.rect[2] as u32, e.rect[3] as u32, e.flags].iter().map(|v| Value::Int((*v).into())).collect();
                let form = vm.str_new(b"l");
                win::invoke(vm, "SetWindowPos", form, &a).map_err(|_| 1235u32)?;
            }
            Ok(1)
        }
        ("SwitchToThisWindow", [h, _alt]) => {
            let h = word(*h)?;
            let user = u(vm)?;
            if user.window(h).is_ok_and(|w| w.style & metrics::WS_MINIMIZE != 0) {
                user.show(h, 9)?;
            }
            user.active = h;
            user.raise(h);
            Ok(0)
        }
        ("AllowSetForegroundWindow", [_pid]) => Ok(1),
        ("LockSetForegroundWindow", [code]) => {
            u(vm)?.session.foreground_lock = word(*code)? == 1;
            Ok(1)
        }
        ("FlashWindow", [h, invert]) => {
            let h = word(*h)?;
            let w = u(vm)?.window_mut(h)?;
            let was = w.ext.flash.0 != 0;
            w.ext.flash = if word(*invert)? != 0 { (u32::from(!was), 0) } else { (0, 0) };
            Ok(u32::from(u(vm)?.active == h))
        }
        ("FlashWindowEx", [p]) => {
            let b = read_bytes(vm, *p, 20)?;
            if w32(&b, 0) != 20 {
                return Err(INVALID_PARAMETER);
            }
            let h = w32(&b, 4);
            let active = u(vm)?.active == h;
            let w = u(vm)?.window_mut(h)?;
            let was = w.ext.flash.0 != 0;
            w.ext.flash = (w32(&b, 8), w32(&b, 12));
            Ok(u32::from(was || active))
        }
        ("AnimateWindow", [h, _time, flags]) => {
            // AW_HIDE 0x10000; the final state is reached at once
            let (h, flags) = (word(*h)?, word(*flags)?);
            let visible = u(vm)?.window(h)?.style & metrics::WS_VISIBLE != 0;
            let hide = flags & 0x1_0000 != 0;
            if hide != visible {
                return Err(INVALID_PARAMETER);
            }
            u(vm)?.show(h, if hide { 0 } else if flags & 0x2_0000 != 0 { 5 } else { 4 })?;
            Ok(1)
        }
        ("SetWindowRgn" | "SetWindowRgnEx", [h, rgn, _redraw]) => {
            let (h, rgn) = (word(*h)?, word(*rgn)?);
            u(vm)?.window(h)?;
            let region = if rgn == 0 {
                None
            } else {
                let r = super::region::get(&state(vm).map_err(|_| 8u32)?.win32_ui.gdi, rgn)?;
                // the system owns the region now: the handle is deleted
                let b = state(vm).map_err(|_| 8u32)?;
                let _ = b.win32_ui.gdi.delete_object(rgn, &mut b.win32_memory);
                Some(r)
            };
            u(vm)?.window_mut(h)?.ext.region = region;
            super::screen::window_changed(vm, h).map_err(|_| 8u32)?;
            Ok(1)
        }
        ("GetWindowRgn" | "GetWindowRgnEx", [h, rgn, ..]) => {
            let r = u(vm)?.window(word(*h)?)?.ext.region.clone();
            match r {
                Some(r) => super::region::set(&mut state(vm).map_err(|_| 8u32)?.win32_ui.gdi, word(*rgn)?, r),
                None => Ok(0),
            }
        }
        ("GetWindowRgnBox", [h, p]) => {
            let r = u(vm)?.window(word(*h)?)?.ext.region.clone();
            match r {
                Some(r) => {
                    put_rect(vm, *p, r.bounds())?;
                    Ok(r.kind())
                }
                None => Ok(0),
            }
        }
        ("SetLayeredWindowAttributes", [h, key, alpha, flags]) => {
            let h = word(*h)?;
            let w = u(vm)?.window_mut(h)?;
            if w.ex_style & 0x0008_0000 == 0 {
                return Err(INVALID_PARAMETER);
            }
            w.ext.layered = Some(Layered { key: word(*key)?, alpha: word(*alpha)? as u8, flags: word(*flags)? & 3 });
            state(vm).map_err(|_| 8u32)?.win32_screen.layered.remove(&h);
            super::screen::window_changed(vm, h).map_err(|_| 8u32)?;
            Ok(1)
        }
        ("GetLayeredWindowAttributes", [h, key, alpha, flags]) => {
            let w = u(vm)?.window(word(*h)?)?.clone();
            let Some(l) = w.ext.layered.filter(|_| w.ex_style & 0x0008_0000 != 0) else { return Err(INVALID_PARAMETER) };
            put32(vm, *key, l.key)?;
            if !null(*alpha) {
                store(vm, *alpha, &[l.alpha]);
            }
            put32(vm, *flags, l.flags)?;
            Ok(1)
        }
        ("UpdateLayeredWindow", [h, _dst, pos, size, src, srcpt, key, blend, flags]) => {
            let info = [Value::Int(word(*h)?.into()), *pos, *size, *src, *srcpt, *key, *blend, *flags];
            super::user_draw::update_layered(vm, &info)
        }
        ("UpdateLayeredWindowIndirect", [h, p]) => {
            // UPDATELAYEREDWINDOWINFO: cbSize, hdcDst, pptDst, psize, hdcSrc, pptSrc, crKey, pblend, dwFlags, prcDirty
            let b = read_bytes(vm, *p, 40)?;
            let v = |i: usize| Value::Int(w32(&b, i * 4).into());
            let info = [Value::Int(word(*h)?.into()), v(2), v(3), v(4), v(5), v(6), v(7), v(8)];
            super::user_draw::update_layered(vm, &info)
        }
        ("SetWindowDisplayAffinity", [h, a]) => {
            let a = word(*a)?;
            if !matches!(a, 0 | 1 | 0x11) {
                return Err(INVALID_PARAMETER);
            }
            u(vm)?.window_mut(word(*h)?)?.ext.affinity = a;
            Ok(1)
        }
        ("GetWindowDisplayAffinity", [h, p]) => {
            let a = u(vm)?.window(word(*h)?)?.ext.affinity;
            put32(vm, *p, a).map(|_| 1)
        }
        ("SetWindowContextHelpId", [h, id]) => {
            u(vm)?.window_mut(word(*h)?)?.ext.help_id = word(*id)?;
            Ok(1)
        }
        ("GetWindowContextHelpId", [h]) => Ok(u(vm)?.window(word(*h)?)?.ext.help_id),
        ("GetTopLevelWindow", [h]) => u(vm)?.ancestor(word(*h)?, 2),
        ("GetWindowMinimizeRect", [h, p]) => {
            let w = u(vm)?.window(word(*h)?)?.clone();
            put_rect(vm, *p, [w.rect[0], w.rect[3] - 24, w.rect[0] + 160, w.rect[3]]).map(|_| 1)
        }
        ("LockWindowUpdate", [h]) => {
            let h = word(*h)?;
            let s = &mut u(vm)?.session;
            if h != 0 && s.locked_update != 0 {
                return Ok(0);
            }
            s.locked_update = h;
            Ok(1)
        }
        ("GetGUIThreadInfo", [tid, p]) => {
            let tid = word(*tid)?;
            if tid != 0 && tid != process::THREAD_ID {
                return Err(INVALID_PARAMETER);
            }
            let b = read_bytes(vm, *p, 4)?;
            if w32(&b, 0) != 48 {
                return Err(INVALID_PARAMETER);
            }
            let user = u(vm)?;
            let caret = user.session.caret;
            let flags = u32::from(caret.is_some_and(|c| c.hidden == 0)) | if user.capture != 0 { 4 } else { 0 };
            let mut out = bytes_of(&[48, flags, user.active, user.focus, user.capture, 0, 0, caret.map_or(0, |c| c.hwnd)]);
            let r = caret.map_or([0; 4], |c| [c.pos[0], c.pos[1], c.pos[0] + c.size[0], c.pos[1] + c.size[1]]);
            out.extend(bytes_of(&r.map(|v| v as u32)));
            store(vm, *p, &out).then_some(1).ok_or(998)
        }
        ("GetAltTabInfo" | "GetAltTabInfoA" | "GetAltTabInfoW", _) => Err(INVALID_PARAMETER),
        ("WindowFromDC", [hdc]) => {
            let dc = state(vm).map_err(|_| 8u32)?.win32_ui.gdi.dc(word(*hdc)?)?.clone();
            Ok(match dc.target {
                crysirror_win32::gdi::Target::Window(h) => h,
                crysirror_win32::gdi::Target::Screen => user32::DESKTOP,
                crysirror_win32::gdi::Target::Memory => 0,
            })
        }
        ("WindowFromPhysicalPoint", [x, y]) => Ok(u(vm)?.window_from_point([signed(*x)?, signed(*y)?])),
        ("PhysicalToLogicalPoint" | "LogicalToPhysicalPoint" | "PhysicalToLogicalPointForPerMonitorDPI" | "LogicalToPhysicalPointForPerMonitorDPI", [h, _p]) => {
            // 96 DPI everywhere: the point is unchanged
            u(vm)?.window(word(*h)?)?;
            Ok(1)
        }
        ("GetDCEx", [h, rgn, flags]) => {
            let (h, rgn, flags) = (word(*h)?, word(*rgn)?, word(*flags)?);
            let form = Value::Nil;
            let _ = form;
            let target = if h == 0 || h == user32::DESKTOP { crysirror_win32::gdi::Target::Screen } else {
                u(vm)?.window(h)?;
                crysirror_win32::gdi::Target::Window(h)
            };
            let hdc = state(vm).map_err(|_| 8u32)?.win32_ui.gdi.create_dc(target)?;
            // DCX_INTERSECTRGN 0x80 / DCX_EXCLUDERGN 0x40 limit drawing
            if rgn > 1 && flags & 0xc0 != 0 {
                let r = super::region::get(&state(vm).map_err(|_| 8u32)?.win32_ui.gdi, rgn)?;
                let clip = if flags & 0x80 != 0 { r } else {
                    let c = u(vm)?.client_rect(h).unwrap_or([0, 0, 0x7fff, 0x7fff]);
                    Region::rect(c).combine(&r, crysirror_win32::gdi::region::Op::Diff)
                };
                state(vm).map_err(|_| 8u32)?.win32_ui.gdi.dc_mut(hdc)?.clip = Some(clip);
            }
            Ok(hdc)
        }
        ("ExcludeUpdateRgn", [hdc, h]) => {
            let (hdc, h) = (word(*hdc)?, word(*h)?);
            let update = u(vm)?.window(h)?.update;
            let g = &mut state(vm).map_err(|_| 8u32)?.win32_ui.gdi;
            let dc = g.dc_mut(hdc)?;
            let base = dc.clip.clone().unwrap_or_else(|| Region::rect([0, 0, 0x7fff, 0x7fff]));
            let r = match update {
                Some(u_) => base.combine(&Region::rect(u_), crysirror_win32::gdi::region::Op::Diff),
                None => base,
            };
            let kind = r.kind();
            dc.clip = Some(r);
            Ok(kind)
        }
        ("GetUpdateRgn", [h, rgn, _erase]) => {
            let update = u(vm)?.window(word(*h)?)?.update;
            let r = update.map_or_else(Region::empty, Region::rect);
            super::region::set(&mut state(vm).map_err(|_| 8u32)?.win32_ui.gdi, word(*rgn)?, r)
        }
        ("ValidateRgn", [h, rgn]) => {
            let (h, rgn) = (word(*h)?, word(*rgn)?);
            let rect = if rgn == 0 { None } else { Some(super::region::get(&state(vm).map_err(|_| 8u32)?.win32_ui.gdi, rgn)?.bounds()) };
            u(vm)?.validate(h, rect).map(|_| 1)
        }
        ("CalculatePopupWindowPosition", [anchor, size, flags, exclude, out]) => {
            let (a, s) = (win::point_at(vm, *anchor)?, win::point_at(vm, *size)?);
            let flags = word(*flags)?;
            let _ = exclude;
            let screen = u(vm)?.screen;
            // TPM_CENTERALIGN 4, TPM_RIGHTALIGN 8, TPM_VCENTERALIGN 0x10, TPM_BOTTOMALIGN 0x20
            let x = match flags & 0xc { 4 => a[0] - s[0] / 2, 8 => a[0] - s[0], _ => a[0] };
            let y = match flags & 0x30 { 0x10 => a[1] - s[1] / 2, 0x20 => a[1] - s[1], _ => a[1] };
            let x = x.clamp(0, (screen[0] as i32 - s[0]).max(0));
            let y = y.clamp(0, (screen[1] as i32 - s[1]).max(0));
            put_rect(vm, *out, [x, y, x + s[0], y + s[1]]).map(|_| 1)
        }
        ("GetShellWindow" | "GetProgmanWindow" | "GetTaskmanWindow", []) => {
            let i = match name { "GetShellWindow" => 0, "GetProgmanWindow" => 1, _ => 2 };
            Ok(u(vm)?.session.shell[i])
        }
        ("SetShellWindow" | "SetShellWindowEx" | "SetProgmanWindow" | "SetTaskmanWindow", _) => Err(ACCESS_DENIED),
        ("GetWindowBand", [h, p]) => {
            u(vm)?.window(word(*h)?)?;
            put32(vm, *p, 1).map(|_| 1) // ZBID_DESKTOP
        }
        ("SetWindowBand", _) => Err(ACCESS_DENIED),
        ("IsInDesktopWindowBand", [h]) => Ok(u32::from(u(vm)?.window(word(*h)?).is_ok())),
        ("GetWindowFeedbackSetting", [h, feedback, flags, size, config]) => {
            let (h, f, _flags) = (word(*h)?, word(*feedback)?, word(*flags)?);
            if !(1..=13).contains(&f) {
                return Err(INVALID_PARAMETER);
            }
            let v = u(vm)?.window(h)?.ext.feedback.get(&f).copied();
            match v {
                Some(v) => {
                    put32(vm, *size, 4)?;
                    put32(vm, *config, v).map(|_| 1)
                }
                None => {
                    put32(vm, *size, 0)?;
                    Ok(1)
                }
            }
        }
        ("SetWindowFeedbackSetting", [h, feedback, _flags, size, config]) => {
            let (h, f, size) = (word(*h)?, word(*feedback)?, word(*size)?);
            if !(1..=13).contains(&f) || (size != 0 && size != 4) {
                return Err(INVALID_PARAMETER);
            }
            let v = if size == 4 { Some(u32::from_le_bytes(read_fixed(vm, *config).ok_or(998u32)?)) } else { None };
            let w = u(vm)?.window_mut(h)?;
            match v {
                Some(v) => w.ext.feedback.insert(f, v),
                None => w.ext.feedback.remove(&f),
            };
            Ok(1)
        }
        ("GetWindowCompositionAttribute" | "SetWindowCompositionAttribute", [h, data]) => {
            // WINDOWCOMPOSITIONATTRIBDATA: attribute, pvData, cbData
            let h = word(*h)?;
            let b = read_bytes(vm, *data, 12)?;
            let (attr, pv, cb) = (w32(&b, 0), w32(&b, 4), w32(&b, 8) as usize);
            if cb > 4096 {
                return Err(INVALID_PARAMETER);
            }
            if name.starts_with("Set") {
                let v = read_bytes(vm, Value::Int(pv.into()), cb)?;
                u(vm)?.window_mut(h)?.ext.composition.insert(attr, v);
                Ok(1)
            } else {
                let v = u(vm)?.window(h)?.ext.composition.get(&attr).cloned().unwrap_or_else(|| vec![0; cb]);
                let n = v.len().min(cb);
                store(vm, Value::Int(pv.into()), &v[..n]).then_some(1).ok_or(998)
            }
        }
        ("PrintWindow", [h, hdc, flags]) => super::user_draw::print_window(vm, word(*h)?, word(*hdc)?, word(*flags)?),
        ("SetPropA" | "SetPropW", [h, key, data]) => {
            let key = prop_key(vm, *key, wide)?;
            let data = word(*data)?;
            let w = u(vm)?.window_mut(word(*h)?)?;
            match w.ext.props.iter_mut().find(|(k, _)| k.matches(&key)) {
                Some(e) => e.1 = data,
                None => w.ext.props.push((key, data)),
            }
            Ok(1)
        }
        ("GetPropA" | "GetPropW", [h, key]) => {
            let key = prop_key(vm, *key, wide)?;
            let w = u(vm)?.window(word(*h)?)?;
            Ok(w.ext.props.iter().find(|(k, _)| k.matches(&key)).map_or(0, |e| e.1))
        }
        ("RemovePropA" | "RemovePropW", [h, key]) => {
            let key = prop_key(vm, *key, wide)?;
            let w = u(vm)?.window_mut(word(*h)?)?;
            match w.ext.props.iter().position(|(k, _)| k.matches(&key)) {
                Some(i) => Ok(w.ext.props.remove(i).1),
                None => Ok(0),
            }
        }
        ("ShutdownBlockReasonCreate", [h, reason]) => {
            let h = word(*h)?;
            let t = text(vm, *reason, true)?;
            u(vm)?.window_mut(h)?.ext.props.retain(|(k, _)| !matches!(k, PropKey::Name(n) if n == "\u{0}ShutdownBlockReason"));
            let p = guest_alloc(vm, &z(&t, true))?;
            u(vm)?.window_mut(h)?.ext.props.push((PropKey::Name("\u{0}ShutdownBlockReason".into()), p));
            Ok(1)
        }
        ("ShutdownBlockReasonDestroy", [h]) => {
            u(vm)?.window_mut(word(*h)?)?.ext.props.retain(|(k, _)| !matches!(k, PropKey::Name(n) if n == "\u{0}ShutdownBlockReason"));
            Ok(1)
        }
        ("ShutdownBlockReasonQuery", [h, buf, count]) => {
            let p = u(vm)?.window(word(*h)?)?.ext.props.iter().find(|(k, _)| matches!(k, PropKey::Name(n) if n == "\u{0}ShutdownBlockReason")).map(|e| e.1);
            let Some(p) = p else { return Err(1168) };
            let t = text(vm, Value::Int(p.into()), true)?;
            let cap = u32::from_le_bytes(read_fixed(vm, *count).ok_or(998u32)?);
            let need = t.encode_utf16().count() as u32 + 1;
            put32(vm, *count, need)?;
            if null(*buf) {
                return Ok(1);
            }
            if cap < need {
                return Err(INSUFFICIENT_BUFFER);
            }
            store(vm, *buf, &z(&t, true)).then_some(1).ok_or(998)
        }
        ("GetClassInfoA" | "GetClassInfoW" | "GetClassInfoExA" | "GetClassInfoExW", [inst, class, out]) => {
            let _ = word(*inst)?;
            let key = win::class_key(vm, *class, wide)?;
            let c = u(vm)?.find_class(&key).cloned().ok_or(1411u32)?;
            let procs = win::default_procs(vm);
            let proc_ = match c.proc_ {
                user32::Proc::Guest(a) => a,
                user32::Proc::Default => procs[usize::from(wide)],
            };
            // lpszClassName is the caller's own string (or atom)
            let name_ptr = super::dword(*class).unwrap_or(u32::from(c.atom));
            let ex = name.contains("Ex");
            if ex {
                let size = w32(&read_bytes(vm, *out, 4)?, 0);
                if size != 48 {
                    return Err(INVALID_PARAMETER);
                }
            }
            let mut fields = vec![c.style, proc_, c.cls_extra, c.wnd_extra, c.instance, c.icon, c.cursor, c.background, c.menu_name, name_ptr];
            if ex {
                fields.insert(0, 48);
                fields.push(c.icon_small);
            }
            store(vm, *out, &bytes_of(&fields)).then_some(u32::from(c.atom)).ok_or(998)
        }
        ("OpenThreadDesktop", [_tid, ..]) => Ok(user32::extra::DESKTOP_HANDLE),
        // ---- MDI and dialogs
        ("TranslateMDISysAccel", [client, msg]) => {
            let m = Msg::from_bytes(&read_fixed(vm, *msg).ok_or(998u32)?);
            let active = u(vm)?.window(word(*client)?)?.ext.control.mdi_active;
            if active == 0 || !matches!(m.message, wm::KEYDOWN | wm::SYSKEYDOWN) {
                return Ok(0);
            }
            let down = win::keys(vm).map_err(|_| 1235u32)?;
            // Ctrl+F4 closes, Ctrl+F6 / Ctrl+Tab moves to the next child
            let cmd = match (down[0x11], m.wparam) {
                (true, 0x73) => 0xf060,
                (true, 0x75 | 0x09) => 0xf040,
                _ => return Ok(0),
            };
            let _ = u(vm)?.post(Msg { hwnd: active, message: wm::SYSCOMMAND, wparam: cmd, ..m });
            Ok(1)
        }
        ("CalcChildScroll" | "ScrollChildren", _) => Ok(0),
        ("GetDialogBaseUnits", []) => Ok(15 << 16 | 7),
        ("MapDialogRect", [_d, r]) => {
            let x = rect_at(vm, *r)?;
            put_rect(vm, *r, [x[0] * 7 / 4, x[1] * 15 / 8, x[2] * 7 / 4, x[3] * 15 / 8]).map(|_| 1)
        }
        ("GetNextDlgTabItem" | "GetNextDlgGroupItem", [d, ctl, previous]) => {
            let (d, ctl, previous) = (word(*d)?, word(*ctl)?, word(*previous)? != 0);
            let user = u(vm)?;
            let all: Vec<u32> = user.descendants(d).into_iter().filter(|&c| user.window(c).is_ok_and(|w| w.style & metrics::WS_VISIBLE != 0 && w.style & metrics::WS_DISABLED == 0)).rev().collect();
            let list: Vec<u32> = if name == "GetNextDlgTabItem" {
                all.into_iter().filter(|&c| user.window(c).is_ok_and(|w| w.style & 0x0001_0000 != 0)).collect()
            } else {
                // the group runs from a WS_GROUP control to the next one
                let start = all.iter().rposition(|&c| c == ctl).map(|i| all[..=i].iter().rposition(|&c| user.window(c).is_ok_and(|w| w.style & 0x0002_0000 != 0)).unwrap_or(0)).unwrap_or(0);
                let end = all[start + 1..].iter().position(|&c| user.window(c).is_ok_and(|w| w.style & 0x0002_0000 != 0)).map_or(all.len(), |i| start + 1 + i);
                all[start..end].to_vec()
            };
            if list.is_empty() {
                return Ok(ctl);
            }
            let n = list.len();
            Ok(match list.iter().position(|&c| c == ctl) {
                Some(i) if previous => list[(i + n - 1) % n],
                Some(i) => list[(i + 1) % n],
                None => list[0],
            })
        }
        ("DlgDirListA" | "DlgDirListW" | "DlgDirListComboBoxA" | "DlgDirListComboBoxW", [d, spec, list_id, static_id, attr]) => {
            let d = word(*d)?;
            let combo = name.contains("ComboBox");
            let entries = dir_entries(vm, word(*attr)?, *spec, wide)?;
            let list_id = word(*list_id)?;
            if list_id != 0 {
                let user = u(vm)?;
                let list = user.windows.iter().find(|(_, w)| w.parent == d && w.id == list_id).map(|(&h, _)| h).ok_or(1421u32)?;
                let c = &mut user.window_mut(list)?.ext.control;
                c.items.clear();
                c.items.extend(entries.into_iter().map(|text| user32::extra::ListItem { text, data: 0, selected: false }));
                c.items.sort_by(|a, b| a.text.to_lowercase().cmp(&b.text.to_lowercase()));
                c.cur = -1;
            }
            let static_id = word(*static_id)?;
            if static_id != 0 {
                let dir = {
                    let b = state(vm).map_err(|_| 8u32)?;
                    b.win32_files.current_directory()
                };
                let user = u(vm)?;
                if let Some((&h, _)) = user.windows.iter().find(|(_, w)| w.parent == d && w.id == static_id) {
                    user.set_text(h, &dir)?;
                }
            }
            let _ = combo;
            Ok(1)
        }
        ("DlgDirSelectExA" | "DlgDirSelectExW" | "DlgDirSelectComboBoxExA" | "DlgDirSelectComboBoxExW", [d, buf, cap, id]) => {
            let (d, id) = (word(*d)?, word(*id)?);
            let user = u(vm)?;
            let list = user.windows.iter().find(|(_, w)| w.parent == d && w.id == id).map(|(&h, _)| h).ok_or(1421u32)?;
            let c = &user.window(list)?.ext.control;
            let Some(item) = usize::try_from(c.cur).ok().and_then(|i| c.items.get(i)).cloned() else { return Ok(0) };
            let (sel, is_dir) = if let Some(inner) = item.text.strip_prefix('[').and_then(|t| t.strip_suffix(']')) {
                let drive = inner.strip_prefix('-').and_then(|t| t.strip_suffix('-')).map(|l| format!("{l}:"));
                (drive.unwrap_or_else(|| format!("{inner}\\")), true)
            } else {
                (item.text.clone(), false)
            };
            put_counted(vm, *buf, &sel, word(*cap)?, wide)?;
            Ok(u32::from(is_dir))
        }
        ("GetListBoxInfo", [h]) => {
            let r = win::send(vm, word(*h)?, 0x1b2, 0, Value::Int(0), false).map_err(|_| 1235u32)?;
            r
        }
        ("GetComboBoxInfo", [h, p]) => {
            let r = win::send(vm, word(*h)?, 0x164, 0, *p, false).map_err(|_| 1235u32)?;
            r
        }
        ("EditWndProc", [h, m, wp, lp]) => {
            let r = win::send(vm, word(*h)?, word(*m)?, word(*wp)?, *lp, false).map_err(|_| 1235u32)?;
            r
        }
        ("SetDialogDpiChangeBehavior" | "SetDialogControlDpiChangeBehavior", [h, ..]) => u(vm)?.window(word(*h)?).map(|_| 1),
        ("GetDialogDpiChangeBehavior" | "GetDialogControlDpiChangeBehavior", [h]) => u(vm)?.window(word(*h)?).map(|_| 0),
        ("SoftModalMessageBox", _) => Err(ACCESS_DENIED),
        ("MB_GetString", [id]) => {
            let label = match word(*id)? {
                0 => "OK", 1 => "キャンセル", 2 => "中止(&A)", 3 => "再試行(&R)", 4 => "無視(&I)",
                5 => "はい(&Y)", 6 => "いいえ(&N)", 7 => "閉じる(&C)", 8 => "ヘルプ", 9 => "再実行(&T)", 10 => "続行(&C)",
                _ => return Ok(0),
            };
            let key: &'static str = match label { "OK" => "mb0", "キャンセル" => "mb1", "中止(&A)" => "mb2", "再試行(&R)" => "mb3", "無視(&I)" => "mb4", "はい(&Y)" => "mb5", "いいえ(&N)" => "mb6", "閉じる(&C)" => "mb7", "ヘルプ" => "mb8", "再実行(&T)" => "mb9", _ => "mb10" };
            super::kernel::interned(vm, key, label, true)
        }
        // ---- messages
        ("ReplyMessage", [_r]) => Ok(0),
        ("InSendMessage", []) => Ok(0),
        ("InSendMessageEx", [_]) => Ok(0),
        ("GetMessagePos" | "GetUnpredictedMessagePos", []) => {
            let p = u(vm)?.session.message_pos;
            Ok((p[1] as u32 & 0xffff) << 16 | (p[0] as u32 & 0xffff))
        }
        ("GetMessageTime", []) => Ok(u(vm)?.session.message_time),
        ("GetMessageExtraInfo", []) => Ok(u(vm)?.session.extra_info),
        ("SetMessageExtraInfo", [v]) => Ok(std::mem::replace(&mut u(vm)?.session.extra_info, word(*v)?)),
        ("GetInputState", []) => {
            win::pump(vm).map_err(|_| 1235u32)?;
            let t = now_ms(vm)?;
            Ok(u32::from(u(vm)?.queue_status(0x7, t) >> 16 != 0))
        }
        ("TranslateMessageEx", [m, _flags]) => {
            let form = vm.str_new(b"l");
            let r = win::invoke(vm, "TranslateMessage", form, &[*m]).map_err(|_| 1235u32)?;
            Ok(super::dword(r).unwrap_or(0))
        }
        ("IsWow64Message", []) => Ok(0),
        ("AttachThreadInput", [a, b, _attach]) => {
            let (a, b) = (word(*a)?, word(*b)?);
            if a == b {
                return Err(INVALID_PARAMETER);
            }
            Ok(1)
        }
        ("IsGUIThread", [_convert]) => Ok(1),
        ("GetSendMessageReceiver" | "QuerySendMessage", [_]) => Ok(0),
        ("SetMessageQueue", [_n]) => Ok(1),
        ("SetCoalescableTimer", [h, id, elapse, proc_, _tolerance]) => {
            let t = now_ms(vm)?;
            u(vm)?.set_timer(word(*h)?, word(*id)?, word(*elapse)?, word(*proc_)?, t)
        }
        ("SetSystemTimer", [h, id, elapse, proc_]) => {
            let t = now_ms(vm)?;
            u(vm)?.set_timer(word(*h)?, word(*id)? | 0x8000_0000, word(*elapse)?, word(*proc_)?, t)
        }
        ("KillSystemTimer", [h, id]) => u(vm)?.kill_timer(word(*h)?, word(*id)? | 0x8000_0000).map(|_| 1),
        ("GetCurrentInputMessageSource", [p]) => {
            // IMDT_KEYBOARD 1 / IMDT_MOUSE 2 from the hardware (IMO_HARDWARE 1)
            let last = u(vm)?.session.message_time;
            let _ = last;
            store(vm, *p, &bytes_of(&[2, 1])).then_some(1).ok_or(998)
        }
        ("IsQueueAttached" | "IsThreadMessageQueueAttached", _) => Ok(0),
        ("DefRawInputProc", [_p, _n, size]) => {
            if word(*size)? != 16 {
                return Err(INVALID_PARAMETER);
            }
            Ok(0)
        }
        ("UnhookWinEvent", [h]) => {
            let h = word(*h)?;
            let s = &mut u(vm)?.session;
            let n = s.win_events.len();
            s.win_events.retain(|k| k.handle != h);
            Ok(u32::from(s.win_events.len() != n))
        }
        ("IsWinEventHookInstalled", [event]) => {
            let e = word(*event)?;
            Ok(u32::from(u(vm)?.session.win_events.iter().any(|k| (k.min..=k.max).contains(&e))))
        }
        ("UnhookWindowsHook", [id, proc_]) => {
            let (id, proc_) = (signed(*id)?, word(*proc_)?);
            let ui = &mut state(vm).map_err(|_| 8u32)?.win32_ui;
            let n = ui.hooks.len();
            if let Some(i) = ui.hooks.iter().position(|x| x.1 == id && x.2 == proc_) {
                ui.hooks.remove(i);
            }
            Ok(u32::from(ui.hooks.len() != n))
        }
        ("ChangeWindowMessageFilter", [m, action]) => {
            u(vm)?.session.filters.insert((0, word(*m)?), word(*action)?);
            Ok(1)
        }
        ("ChangeWindowMessageFilterEx", [h, m, action, status]) => {
            let (h, m, a) = (word(*h)?, word(*m)?, word(*action)?);
            u(vm)?.window(h)?;
            if a > 2 {
                return Err(INVALID_PARAMETER);
            }
            u(vm)?.session.filters.insert((h, m), a);
            if !null(*status) {
                let b = read_bytes(vm, *status, 8)?;
                let mut out = b.clone();
                out[4..8].copy_from_slice(&0u32.to_le_bytes()); // MSGFLTINFO_NONE
                store(vm, *status, &out);
            }
            Ok(1)
        }
        // ---- keyboard and mouse
        ("ToAscii" | "ToAsciiEx" | "ToUnicode" | "ToUnicodeEx", [vk, scan, st, out, rest @ ..]) => {
            let (vk, scan) = (word(*vk)?, word(*scan)?);
            if scan & 0x8000 != 0 {
                return Ok(0); // key release
            }
            let state_ = key_state_bytes(vm, *st)?;
            let Some(c) = keyboard::to_char(vk, &state_) else { return Ok(0) };
            if name.starts_with("ToUnicode") {
                let cap = rest.first().map(|v| word(*v)).transpose()?.unwrap_or(0);
                if cap == 0 {
                    return Ok(0);
                }
                store(vm, *out, &c.to_le_bytes()).then_some(1).ok_or(998)
            } else {
                store(vm, *out, &[c as u8, 0]).then_some(1).ok_or(998)
            }
        }
        ("VkKeyScanA" | "VkKeyScanW" | "VkKeyScanExA" | "VkKeyScanExW", [ch, ..]) => {
            let c = word(*ch)?;
            let unit = if name.contains('W') { c as u16 } else { crysirror_win32::nls::cp932::decode(&[c as u8]).first().copied().unwrap_or(0) };
            Ok(u32::from(keyboard::vk_key_scan(unit)))
        }
        ("OemKeyScan", [ch]) => {
            let c = word(*ch)? as u16;
            let r = keyboard::vk_key_scan(c);
            if r == 0xffff {
                return Ok(u32::MAX);
            }
            let scan = keyboard::map_virtual_key(u32::from(r & 0xff), 0);
            Ok(u32::from(r >> 8) << 16 | scan)
        }
        ("GetKeyboardLayoutNameA" | "GetKeyboardLayoutNameW", [buf]) => {
            let l = u(vm)?.session.layout_active;
            let s = format!("{:08X}", l & 0xffff);
            store(vm, *buf, &z(&s, wide)).then_some(1).ok_or(998)
        }
        ("LoadKeyboardLayoutA" | "LoadKeyboardLayoutW" | "LoadKeyboardLayoutEx", [.., id, flags]) => {
            let id = *id;
            let flags = word(*flags)?;
            let s = text(vm, id, wide || name == "LoadKeyboardLayoutEx")?;
            let lang = u32::from_str_radix(s.trim(), 16).map_err(|_| INVALID_PARAMETER)? & 0xffff;
            // only the Japanese layout is installed; others load as unavailable
            if lang != 0x0411 {
                return Ok(0);
            }
            let l = keyboard::LAYOUT;
            if flags & 1 != 0 {
                u(vm)?.session.layout_active = l;
            }
            Ok(l)
        }
        ("ActivateKeyboardLayout", [h, _flags]) => {
            let h = word(*h)?;
            let s = &mut u(vm)?.session;
            let target = match h {
                0 | 1 => s.layout_active,
                h if s.keyboard_layouts.contains(&h) => h,
                _ => return Err(INVALID_PARAMETER),
            };
            Ok(std::mem::replace(&mut s.layout_active, target))
        }
        ("UnloadKeyboardLayout", [h]) => {
            let h = word(*h)?;
            if h == keyboard::LAYOUT {
                return Err(INVALID_PARAMETER); // the only layout stays loaded
            }
            Err(INVALID_PARAMETER)
        }
        ("GetKBCodePage", []) => Ok(932),
        ("SetKeyboardState", [p]) => {
            read_bytes(vm, *p, 256)?;
            Ok(1)
        }
        ("GetLastInputInfo", [p]) => {
            let b = read_bytes(vm, *p, 8)?;
            if w32(&b, 0) != 8 {
                return Err(INVALID_PARAMETER);
            }
            let t = u(vm)?.session.last_input;
            store(vm, *p, &bytes_of(&[8, t])).then_some(1).ok_or(998)
        }
        // blocking the host's input needs high integrity
        ("BlockInput", [_b]) => Err(ACCESS_DENIED),
        ("RegisterHotKey", [h, id, mods, vk]) => {
            let (h, id, mods, vk) = (word(*h)?, signed(*id)?, word(*mods)?, word(*vk)?);
            if h != 0 {
                u(vm)?.window(h)?;
            }
            let s = &mut u(vm)?.session;
            if s.hotkeys.values().any(|&(m, k)| m & 0xf == mods & 0xf && k == vk) {
                return Err(1409); // ERROR_HOTKEY_ALREADY_REGISTERED
            }
            s.hotkeys.insert((h, id), (mods, vk));
            Ok(1)
        }
        ("UnregisterHotKey", [h, id]) => {
            let removed = u(vm)?.session.hotkeys.remove(&(word(*h)?, signed(*id)?));
            if removed.is_some() { Ok(1) } else { Err(1419) }
        }
        ("GetDoubleClickTime", []) => Ok(u(vm)?.session.double_click),
        ("SetDoubleClickTime", [t]) => {
            let t = word(*t)?;
            u(vm)?.session.double_click = if t == 0 { 500 } else { t.min(5000) };
            Ok(1)
        }
        ("SwapMouseButton", [swap]) => Ok(u32::from(std::mem::replace(&mut u(vm)?.session.swapped_buttons, word(*swap)? != 0))),
        ("GetMouseMovePointsEx", [size, input, out, count, _res]) => {
            if word(*size)? != 16 {
                return Err(INVALID_PARAMETER);
            }
            let b = read_bytes(vm, *input, 16)?;
            let (count, p) = (word(*count)?, win::cursor_screen(vm)?);
            if count == 0 || count > 64 {
                return Err(INVALID_PARAMETER);
            }
            if i32_at(&b, 0) != p[0] || i32_at(&b, 4) != p[1] {
                return Err(1170); // ERROR_POINT_NOT_FOUND
            }
            let t = u(vm)?.session.last_input;
            store(vm, *out, &bytes_of(&[p[0] as u32, p[1] as u32, t, 0])).then_some(1).ok_or(998)
        }
        ("DragObject", _) => Ok(0),
        ("GetPhysicalCursorPos", [p]) => {
            let pt = win::cursor_screen(vm)?;
            put_point(vm, *p, pt).map(|_| 1)
        }
        ("SetPhysicalCursorPos", [x, y]) => {
            let form = vm.str_new(b"l");
            let r = win::invoke(vm, "SetCursorPos", form, &[*x, *y]).map_err(|_| 1235u32)?;
            Ok(super::dword(r).unwrap_or(0))
        }
        ("GetCursor", []) => Ok(u(vm)?.cursor),
        ("GetCursorInfo", [p]) => {
            let b = read_bytes(vm, *p, 4)?;
            if w32(&b, 0) != 20 {
                return Err(INVALID_PARAMETER);
            }
            let pt = win::cursor_screen(vm)?;
            let user = u(vm)?;
            let (flags, cursor) = (u32::from(user.cursor_shown()), user.cursor);
            store(vm, *p, &bytes_of(&[20, flags, cursor, pt[0] as u32, pt[1] as u32])).then_some(1).ok_or(998)
        }
        ("SetSystemCursor", [h, id]) => {
            let (h, id) = (word(*h)?, word(*id)?);
            if win::system_cursor(id).is_none() {
                return Err(INVALID_PARAMETER);
            }
            u(vm)?.session.system_cursors.insert(id, h);
            Ok(1)
        }
        ("ShowSystemCursor", [show]) => {
            u(vm)?.session.cursor_shown_system = word(*show)? != 0;
            Ok(1)
        }
        ("GetCursorFrameInfo" | "SetCursorContents", _) => Err(NOT_IMPLEMENTED),
        ("GetInputLocaleInfo", _) => Err(NOT_IMPLEMENTED),
        // ---- raw input
        ("RegisterRawInputDevices", [list, n, size]) => {
            let (n, size) = (word(*n)? as usize, word(*size)?);
            if size != 12 || n == 0 || n > 64 {
                return Err(INVALID_PARAMETER);
            }
            let b = read_bytes(vm, *list, n * 12)?;
            for d in b.chunks_exact(12) {
                let dev = RawDevice { page: u16::from_le_bytes([d[0], d[1]]), usage: u16::from_le_bytes([d[2], d[3]]), flags: w32(d, 4), target: w32(d, 8) };
                // RIDEV_REMOVE 1 needs a NULL target
                if dev.flags & 1 != 0 && dev.target != 0 {
                    return Err(INVALID_PARAMETER);
                }
                if dev.target != 0 {
                    u(vm)?.window(dev.target)?;
                }
                let s = &mut u(vm)?.session;
                s.raw_devices.retain(|x| !(x.page == dev.page && x.usage == dev.usage));
                if dev.flags & 1 == 0 {
                    s.raw_devices.push(dev);
                }
            }
            Ok(1)
        }
        ("GetRegisteredRawInputDevices", [list, n, size]) => {
            if word(*size)? != 12 {
                return Err(INVALID_PARAMETER);
            }
            let devices = u(vm)?.session.raw_devices.clone();
            let cap = u32::from_le_bytes(read_fixed(vm, *n).ok_or(998u32)?);
            if null(*list) || (cap as usize) < devices.len() {
                put32(vm, *n, devices.len() as u32)?;
                if null(*list) {
                    return Ok(0);
                }
                return Err(INSUFFICIENT_BUFFER);
            }
            let mut out = Vec::new();
            for d in &devices {
                out.extend_from_slice(&d.page.to_le_bytes());
                out.extend_from_slice(&d.usage.to_le_bytes());
                out.extend(bytes_of(&[d.flags, d.target]));
            }
            store(vm, *list, &out).then_some(devices.len() as u32).ok_or(998)
        }
        ("GetRawInputDeviceList", [list, n, size]) => {
            if word(*size)? != 8 {
                return Err(INVALID_PARAMETER);
            }
            let devices = [(RAW_MOUSE, 0u32), (RAW_KEYBOARD, 1)];
            if null(*list) {
                put32(vm, *n, devices.len() as u32)?;
                return Ok(0);
            }
            let cap = u32::from_le_bytes(read_fixed(vm, *n).ok_or(998u32)?);
            if (cap as usize) < devices.len() {
                put32(vm, *n, devices.len() as u32)?;
                return Err(INSUFFICIENT_BUFFER);
            }
            let out: Vec<u8> = devices.iter().flat_map(|(h, t)| bytes_of(&[*h, *t])).collect();
            store(vm, *list, &out).then_some(devices.len() as u32).ok_or(998)
        }
        ("GetRawInputDeviceInfoA" | "GetRawInputDeviceInfoW", [dev, cmd, data, size]) => {
            let (dev, cmd) = (word(*dev)?, word(*cmd)?);
            if dev != RAW_MOUSE && dev != RAW_KEYBOARD {
                return Err(INVALID_HANDLE);
            }
            let keyboard = dev == RAW_KEYBOARD;
            let (payload, units): (Vec<u8>, u32) = match cmd {
                // RIDI_DEVICENAME: characters including the terminator
                0x2000_0007 => {
                    let n = if keyboard { "\\\\?\\HID#VID_0000&PID_0001#0#{884b96c3-56ef-11d1-bc8c-00a0c91405dd}" } else { "\\\\?\\HID#VID_0000&PID_0002#0#{378de44c-56ef-11d1-bc8c-00a0c91405dd}" };
                    let b = z(n, wide);
                    let count = (b.len() / if wide { 2 } else { 1 }) as u32;
                    (b, count)
                }
                // RIDI_DEVICEINFO: RID_DEVICE_INFO (32 bytes)
                0x2000_000b => {
                    let b = if keyboard { bytes_of(&[32, 1, 7, 2, 1, 12, 3, 106]) } else { bytes_of(&[32, 0, 1, 3, 100, 0, 0, 0]) };
                    (b, 32)
                }
                // RIDI_PREPARSEDDATA: keyboards and mice have none
                0x2000_0005 => {
                    put32(vm, *size, 0)?;
                    return Ok(0);
                }
                _ => return Err(INVALID_PARAMETER),
            };
            let cap = u32::from_le_bytes(read_fixed(vm, *size).ok_or(998u32)?);
            if null(*data) {
                put32(vm, *size, units)?;
                return Ok(0);
            }
            if cmd == 0x2000_000b && cap != 32 && cap < 32 {
                put32(vm, *size, 32)?;
                return Err(INSUFFICIENT_BUFFER);
            }
            if cap < units {
                put32(vm, *size, units)?;
                return Err(INSUFFICIENT_BUFFER);
            }
            store(vm, *data, &payload).then_some(units).ok_or(998)
        }
        ("GetRawInputData", [h, cmd, data, size, header]) => {
            if word(*header)? != 16 {
                return Err(INVALID_PARAMETER);
            }
            let rec = state(vm).map_err(|_| 8u32)?.win32_ui.raw_inputs.get(&word(*h)?).cloned().ok_or(INVALID_HANDLE)?;
            let rec = match word(*cmd)? {
                0x1000_0003 => rec,
                0x1000_0005 => rec[..16].to_vec(),
                _ => return Err(INVALID_PARAMETER),
            };
            if null(*data) {
                put32(vm, *size, rec.len() as u32)?;
                return Ok(0);
            }
            let cap = u32::from_le_bytes(read_fixed(vm, *size).ok_or(998u32)?);
            if (cap as usize) < rec.len() {
                return Err(INSUFFICIENT_BUFFER);
            }
            store(vm, *data, &rec).then_some(rec.len() as u32).ok_or(998)
        }
        ("GetRawInputBuffer", [data, size, header]) => {
            if word(*header)? != 16 {
                return Err(INVALID_PARAMETER);
            }
            // WM_INPUT messages still queued, removed as they are read
            let handles: Vec<u32> = u(vm)?.queue.iter().filter(|m| m.message == 0xff).map(|m| m.lparam).collect();
            let ui = &state(vm).map_err(|_| 8u32)?.win32_ui;
            let recs: Vec<Vec<u8>> = handles.iter().filter_map(|h| ui.raw_inputs.get(h).cloned()).collect();
            if null(*data) {
                let largest = recs.iter().map(Vec::len).max().unwrap_or(0) as u32;
                put32(vm, *size, largest)?;
                return Ok(0);
            }
            let cap = u32::from_le_bytes(read_fixed(vm, *size).ok_or(998u32)?) as usize;
            let mut out = Vec::new();
            let mut n = 0;
            for r in &recs {
                let padded = (r.len() + 3) & !3;
                if out.len() + padded > cap {
                    break;
                }
                out.extend_from_slice(r);
                out.resize(out.len().div_ceil(4) * 4, 0);
                n += 1;
            }
            let taken: Vec<u32> = handles[..n].to_vec();
            u(vm)?.queue.retain(|m| !(m.message == 0xff && taken.contains(&m.lparam)));
            store(vm, *data, &out).then_some(n as u32).ok_or(998)
        }
        // ---- pointer input: the mouse is pointer 1 once EnableMouseInPointer is on
        ("EnableMouseInPointer", [on]) => {
            let ui = &mut state(vm).map_err(|_| 8u32)?.win32_ui;
            if ui.mouse_in_pointer.is_some() {
                return Err(ACCESS_DENIED); // set once per process
            }
            ui.mouse_in_pointer = Some(word(*on)? != 0);
            Ok(1)
        }
        ("IsMouseInPointerEnabled", []) => Ok(u32::from(state(vm).map_err(|_| 8u32)?.win32_ui.mouse_in_pointer == Some(true))),
        ("GetPointerType", [id, p]) => {
            pointer_id(vm, *id)?;
            put32(vm, *p, 4).map(|_| 1) // PT_MOUSE
        }
        ("GetPointerCursorId", [id, p]) => {
            pointer_id(vm, *id)?;
            put32(vm, *p, 0).map(|_| 1)
        }
        ("GetPointerInfo" | "GetPointerFrameInfo" | "GetPointerInfoHistory" | "GetPointerFrameInfoHistory", [id, rest @ ..]) => {
            pointer_id(vm, *id)?;
            let info = pointer_info(vm)?;
            let out = match rest {
                [p] => *p,
                [count, p] | [_, count, p] => {
                    put32(vm, *count, 1)?;
                    if null(*p) {
                        return Ok(1);
                    }
                    *p
                }
                _ => return Err(INVALID_PARAMETER),
            };
            if name.contains("Frame") && rest.len() == 2 {
                put32(vm, rest[0], 1)?;
            }
            store(vm, out, &info).then_some(1).ok_or(998)
        }
        ("GetPointerTouchInfo" | "GetPointerTouchInfoHistory" | "GetPointerFrameTouchInfo" | "GetPointerFrameTouchInfoHistory"
        | "GetPointerPenInfo" | "GetPointerPenInfoHistory" | "GetPointerFramePenInfo" | "GetPointerFramePenInfoHistory", [id, ..]) => {
            pointer_id(vm, *id)?;
            Err(1629) // ERROR_DATATYPE_MISMATCH: the pointer is a mouse
        }
        ("GetPointerDevices", [count, _p]) => put32(vm, *count, 0).map(|_| 1),
        ("GetPointerDevice" | "GetPointerDeviceProperties" | "GetPointerDeviceRects" | "GetPointerDeviceCursors" | "GetPointerDeviceOrientation"
        | "GetRawPointerDeviceData" | "GetExtendedPointerDeviceProperty" | "GetPointerDeviceInputSpace" | "SetPointerDeviceInputSpace", _) => Err(INVALID_PARAMETER),
        ("GetPointerInputTransform" | "GetPointerFrameTimes" | "GetPointerFrameArrivalTimes", [id, ..]) => {
            pointer_id(vm, *id)?;
            Err(INVALID_PARAMETER)
        }
        ("SkipPointerFrameMessages", [id]) => pointer_id(vm, *id).map(|_| 1),
        ("RegisterPointerDeviceNotifications", [h, _range]) => u(vm)?.window(word(*h)?).map(|_| 1),
        ("RegisterPointerInputTarget" | "RegisterPointerInputTargetEx" | "UnregisterPointerInputTarget" | "UnregisterPointerInputTargetEx", _) => Err(ACCESS_DENIED),
        ("InputSpaceRegionFromPoint", _) => Err(NOT_IMPLEMENTED),
        // ---- touch and gestures: no touch digitizer is attached
        ("RegisterTouchWindow", [h, flags]) => {
            u(vm)?.window_mut(word(*h)?)?.ext.touch = word(*flags)? | 0x8000_0000;
            Ok(1)
        }
        ("UnregisterTouchWindow", [h]) => {
            u(vm)?.window_mut(word(*h)?)?.ext.touch = 0;
            Ok(1)
        }
        ("IsTouchWindow", [h, flags]) => {
            let t = u(vm)?.window(word(*h)?)?.ext.touch;
            put32(vm, *flags, t & 0x7fff_ffff)?;
            Ok(u32::from(t != 0))
        }
        ("GetTouchInputInfo" | "CloseTouchInputHandle" | "GetGestureInfo" | "CloseGestureInfoHandle" | "GetGestureExtraArgs", _) => Err(INVALID_HANDLE),
        ("SetGestureConfig", [h, _res, n, _cfg, size]) => {
            u(vm)?.window(word(*h)?)?;
            if word(*size)? != 12 || word(*n)? == 0 {
                return Err(INVALID_PARAMETER);
            }
            Ok(1)
        }
        ("GetGestureConfig", [h, _res, _flags, n, cfg, size]) => {
            u(vm)?.window(word(*h)?)?;
            if word(*size)? != 12 {
                return Err(INVALID_PARAMETER);
            }
            // every gesture enabled (GC_ALLGESTURES 1), as by default
            let count = u32::from_le_bytes(read_fixed(vm, *n).ok_or(998u32)?);
            let b = read_bytes(vm, *cfg, count as usize * 12)?;
            let mut out = b.clone();
            for c in out.chunks_exact_mut(12) {
                c[4..8].copy_from_slice(&1u32.to_le_bytes());
                c[8..12].copy_from_slice(&0u32.to_le_bytes());
            }
            store(vm, *cfg, &out).then_some(1).ok_or(998)
        }
        ("RegisterTouchHitTestingWindow", [h, _v]) => u(vm)?.window(word(*h)?).map(|_| 1),
        ("EvaluateProximityToRect" | "EvaluateProximityToPolygon" | "PackTouchHitTestingProximityEvaluation", _) => Err(NOT_SUPPORTED),
        // ---- input injection maps onto SendInput
        ("InitializeTouchInjection" | "InjectTouchInput" | "InitializePointerDeviceInjection" | "InitializePointerDeviceInjectionEx"
        | "InjectPointerInput" | "CreateSyntheticPointerDevice" | "DestroySyntheticPointerDevice" | "InjectSyntheticPointerInput"
        | "InitializeInputDeviceInjection" | "InjectDeviceInput" | "InitializeGenericHidInjection" | "InjectGenericHidInput" | "RemoveInjectionDevice", _) => Err(NOT_SUPPORTED),
        ("InjectMouseInput" | "InjectKeyboardInput", [list, n]) => {
            // INJECTED_INPUT_MOUSE_INFO (24) / INJECTED_INPUT_KEYBOARD_INFO (16) as INPUT records
            let n = word(*n)? as usize;
            let mouse = name == "InjectMouseInput";
            let size = if mouse { 24 } else { 16 };
            let b = read_bytes(vm, *list, n * size)?;
            let mut inputs = Vec::new();
            for r in b.chunks_exact(size) {
                let mut rec = vec![0u8; 28];
                if mouse {
                    rec[..4].copy_from_slice(&0u32.to_le_bytes());
                    rec[4..20].copy_from_slice(&r[..16]);
                    rec[20..24].copy_from_slice(&r[16..20]);
                } else {
                    rec[..4].copy_from_slice(&1u32.to_le_bytes());
                    rec[4..8].copy_from_slice(&r[..4]);
                    rec[8..12].copy_from_slice(&r[4..8]);
                    rec[12..16].copy_from_slice(&r[8..12]);
                }
                inputs.extend(rec);
            }
            let p = guest_alloc(vm, &inputs)?;
            let form = vm.str_new(b"l");
            win::invoke(vm, "SendInput", form, &[Value::Int(n as i64), Value::Int(p.into()), Value::Int(28)]).map_err(|_| 1235u32)?;
            Ok(1)
        }
        // ---- scroll bars
        ("SetScrollInfo", [h, bar, p, redraw]) => {
            let (h, bar) = (word(*h)?, word(*bar)?);
            let bar = match bar { 0 => 0, 1 => 1, 2 => 2, _ => return Err(INVALID_PARAMETER) };
            let info = u(vm)?.window(h)?.ext.scroll[bar];
            set_scroll_info(vm, h, bar, *p, info, word(*redraw)? != 0)
        }
        ("GetScrollInfo", [h, bar, p]) => {
            let bar = match word(*bar)? { 0 => 0, 1 => 1, 2 => 2, _ => return Err(INVALID_PARAMETER) };
            let info = u(vm)?.window(word(*h)?)?.ext.scroll[bar];
            get_scroll_info(vm, *p, info)
        }
        ("SetScrollPos", [h, bar, pos, _redraw]) => {
            let bar = match word(*bar)? { 0 => 0, 1 => 1, 2 => 2, _ => return Err(INVALID_PARAMETER) };
            let w = u(vm)?.window_mut(word(*h)?)?;
            let s = &mut w.ext.scroll[bar];
            let old = s.pos;
            s.pos = signed(*pos)?;
            s.clamp();
            Ok(old as u32)
        }
        ("GetScrollPos", [h, bar]) => {
            let bar = match word(*bar)? { 0 => 0, 1 => 1, 2 => 2, _ => return Err(INVALID_PARAMETER) };
            Ok(u(vm)?.window(word(*h)?)?.ext.scroll[bar].pos as u32)
        }
        ("SetScrollRange", [h, bar, min, max, _redraw]) => {
            let bar = match word(*bar)? { 0 => 0, 1 => 1, 2 => 2, _ => return Err(INVALID_PARAMETER) };
            let (min, max) = (signed(*min)?, signed(*max)?);
            if i64::from(max) - i64::from(min) > 0x7fff_ffff {
                return Err(1448); // ERROR_INVALID_SCROLLBAR_RANGE
            }
            let w = u(vm)?.window_mut(word(*h)?)?;
            let s = &mut w.ext.scroll[bar];
            s.min = min;
            s.max = max;
            s.clamp();
            if bar < 2 {
                s.shown = max > min;
                let flag = if bar == 0 { 0x0010_0000 } else { 0x0020_0000 };
                if max > min { w.style |= flag } else { w.style &= !flag }
            }
            Ok(1)
        }
        ("GetScrollRange", [h, bar, min, max]) => {
            let bar = match word(*bar)? { 0 => 0, 1 => 1, 2 => 2, _ => return Err(INVALID_PARAMETER) };
            let s = u(vm)?.window(word(*h)?)?.ext.scroll[bar];
            put32(vm, *min, s.min as u32)?;
            put32(vm, *max, s.max as u32).map(|_| 1)
        }
        ("ShowScrollBar", [h, bar, show]) => {
            let (h, bar, show) = (word(*h)?, word(*bar)?, word(*show)? != 0);
            let w = u(vm)?.window_mut(h)?;
            let bars: &[usize] = match bar { 0 => &[0], 1 => &[1], 2 => &[2], 3 => &[0, 1], _ => return Err(INVALID_PARAMETER) };
            for &b in bars {
                w.ext.scroll[b].shown = show;
                if b < 2 {
                    let flag = if b == 0 { 0x0010_0000 } else { 0x0020_0000 };
                    if show { w.style |= flag } else { w.style &= !flag }
                }
            }
            if bar == 2 {
                if show { w.style |= metrics::WS_VISIBLE } else { w.style &= !metrics::WS_VISIBLE }
            }
            Ok(1)
        }
        ("EnableScrollBar", [h, bar, arrows]) => {
            let (h, bar, arrows) = (word(*h)?, word(*bar)?, word(*arrows)? & 3);
            let w = u(vm)?.window_mut(h)?;
            let bars: &[usize] = match bar { 0 => &[0], 1 => &[1], 2 => &[2], 3 => &[0, 1], _ => return Err(INVALID_PARAMETER) };
            let mut changed = false;
            for &b in bars {
                changed |= w.ext.scroll[b].disabled != arrows;
                w.ext.scroll[b].disabled = arrows;
            }
            Ok(u32::from(changed))
        }
        ("GetScrollBarInfo", [h, id, p]) => scroll_bar_info(vm, word(*h)?, signed(*id)?, *p),
        // ---- caret
        ("CreateCaret", [h, bitmap, w, hh]) => {
            let h = word(*h)?;
            u(vm)?.window(h)?;
            let (bm, mut size) = (word(*bitmap)?, [signed(*w)?, signed(*hh)?]);
            if bm > 1 && let Ok(b) = state(vm).map_err(|_| 8u32)?.win32_ui.gdi.bitmap(bm) {
                size = [b.width as i32, b.height as i32];
            }
            if size[0] == 0 {
                size[0] = 1;
            }
            if size[1] == 0 {
                size[1] = 16;
            }
            u(vm)?.session.caret = Some(Caret { hwnd: h, bitmap: bm, size, pos: [0, 0], hidden: 1 });
            Ok(1)
        }
        ("DestroyCaret", []) => {
            u(vm)?.session.caret.take().ok_or(1425u32).map(|_| 1)
        }
        ("ShowCaret" | "HideCaret", [h]) => {
            let h = word(*h)?;
            let c = u(vm)?.session.caret.as_mut().ok_or(1425u32)?;
            if h != 0 && c.hwnd != h {
                return Err(1425);
            }
            if name == "ShowCaret" {
                if c.hidden == 0 {
                    return Err(1425);
                }
                c.hidden -= 1;
            } else {
                c.hidden += 1;
            }
            Ok(1)
        }
        ("SetCaretPos", [x, y]) => {
            let c = u(vm)?.session.caret.as_mut().ok_or(1425u32)?;
            c.pos = [signed(*x)?, signed(*y)?];
            Ok(1)
        }
        ("GetCaretPos", [p]) => {
            let pos = u(vm)?.session.caret.map_or([0, 0], |c| c.pos);
            put_point(vm, *p, pos).map(|_| 1)
        }
        ("SetCaretBlinkTime", [t]) => {
            u(vm)?.session.caret_blink = word(*t)?;
            Ok(1)
        }
        ("GetCaretBlinkTime", []) => Ok(u(vm)?.session.caret_blink),
        // ---- clipboard
        ("OpenClipboard", [h]) => {
            let h = word(*h)?;
            if h != 0 {
                u(vm)?.window(h)?;
            }
            let c = &mut u(vm)?.session.clipboard;
            if c.open.is_some() {
                return Err(5);
            }
            c.open = Some(h);
            c.emptied = false;
            Ok(1)
        }
        ("CloseClipboard", []) => {
            let c = &mut u(vm)?.session.clipboard;
            if c.open.take().is_none() {
                return Err(CLIPBOARD_NOT_OPEN);
            }
            if c.emptied {
                clip_changed(vm).map_err(|_| 1235u32)?;
            }
            Ok(1)
        }
        ("EmptyClipboard", []) => {
            let owner_prev = u(vm)?.session.clipboard.owner;
            let c = &mut u(vm)?.session.clipboard;
            let Some(open) = c.open else { return Err(CLIPBOARD_NOT_OPEN) };
            let handles: Vec<u32> = std::mem::take(&mut c.data).into_values().collect();
            c.owner = open;
            c.emptied = true;
            if owner_prev != 0 && owner_prev != open {
                win::send(vm, owner_prev, 0x307, 0, Value::Int(0), false).map_err(|_| 1235u32)?.ok(); // WM_DESTROYCLIPBOARD
            }
            let b = state(vm).map_err(|_| 8u32)?;
            if let Ok(hp) = b.win32_heaps.process(&mut b.win32_memory) {
                let heap = b.win32_heaps.get(hp)?;
                for g in handles {
                    let _ = b.win32_global.free(heap, g);
                }
            }
            Ok(1)
        }
        ("SetClipboardData", [f, data]) => {
            let (f, g) = (word(*f)?, word(*data)?);
            let c = &mut u(vm)?.session.clipboard;
            if c.open.is_none() {
                return Err(CLIPBOARD_NOT_OPEN);
            }
            if !c.emptied && c.owner != c.open.unwrap_or(0) {
                return Err(CLIPBOARD_NOT_OPEN);
            }
            c.data.insert(f, g);
            c.emptied = true;
            Ok(if g == 0 { 0 } else { g })
        }
        ("GetClipboardData", [f]) => {
            let f = word(*f)?;
            let c = u(vm)?.session.clipboard.clone();
            if c.open.is_none() {
                return Err(CLIPBOARD_NOT_OPEN);
            }
            if let Some(&g) = c.data.get(&f) {
                if g == 0 && c.owner != 0 {
                    // delayed rendering: WM_RENDERFORMAT to the owner
                    win::send(vm, c.owner, 0x305, f, Value::Int(0), false).map_err(|_| 1235u32)?.ok();
                    return Ok(u(vm)?.session.clipboard.data.get(&f).copied().unwrap_or(0));
                }
                return Ok(g);
            }
            // synthesized text formats
            if matches!(f, 1 | 7 | 13) {
                let Some(t) = clipboard_text(vm).map_err(|_| 1235u32)? else { return Ok(0) };
                let g = global_new(vm, &z(&t, f == 13))?;
                u(vm)?.session.clipboard.data.insert(f, g);
                return Ok(g);
            }
            if f == 16 && clip_formats(vm)?.contains(&16) {
                let g = global_new(vm, &0x0411u32.to_le_bytes())?;
                u(vm)?.session.clipboard.data.insert(16, g);
                return Ok(g);
            }
            Ok(0)
        }
        ("IsClipboardFormatAvailable", [f]) => {
            let f = word(*f)?;
            Ok(u32::from(clip_formats(vm)?.contains(&f)))
        }
        ("CountClipboardFormats", []) => Ok(clip_formats(vm)?.len() as u32),
        ("EnumClipboardFormats", [f]) => {
            if u(vm)?.session.clipboard.open.is_none() {
                return Err(CLIPBOARD_NOT_OPEN);
            }
            let f = word(*f)?;
            let list = clip_formats(vm)?;
            let next = if f == 0 { list.first().copied() } else { list.iter().position(|&x| x == f).and_then(|i| list.get(i + 1).copied()) };
            if next.is_none() {
                state(vm).map_err(|_| 8u32)?.wininet.set_last_error(0);
            }
            Ok(next.unwrap_or(0))
        }
        ("GetClipboardFormatNameA" | "GetClipboardFormatNameW", [f, buf, cap]) => {
            let f = word(*f)?;
            if f < 0xc000 {
                return Err(INVALID_PARAMETER);
            }
            let n = u(vm)?.registered_name(f).ok_or(INVALID_PARAMETER)?;
            put_counted(vm, *buf, &n, word(*cap)?, wide)
        }
        ("GetClipboardOwner", []) => Ok(u(vm)?.session.clipboard.owner),
        ("GetOpenClipboardWindow", []) => Ok(u(vm)?.session.clipboard.open.unwrap_or(0)),
        ("GetClipboardSequenceNumber", []) => Ok(u(vm)?.session.clipboard.sequence),
        ("GetPriorityClipboardFormat", [list, n]) => {
            let n = signed(*n)?;
            if n <= 0 {
                return Err(INVALID_PARAMETER);
            }
            let wanted: Vec<u32> = read_bytes(vm, *list, n as usize * 4)?.chunks_exact(4).map(|c| u32::from_le_bytes(c.try_into().unwrap())).collect();
            let have = clip_formats(vm)?;
            if have.is_empty() {
                return Ok(0);
            }
            Ok(wanted.into_iter().find(|f| have.contains(f)).unwrap_or(u32::MAX))
        }
        ("GetUpdatedClipboardFormats", [list, cap, out]) => {
            let have = clip_formats(vm)?;
            put32(vm, *out, have.len() as u32)?;
            if (word(*cap)? as usize) < have.len() {
                return Err(INSUFFICIENT_BUFFER);
            }
            store(vm, *list, &bytes_of(&have)).then_some(1).ok_or(998)
        }
        ("SetClipboardViewer", [h]) => {
            let h = word(*h)?;
            u(vm)?.window(h)?;
            let old = std::mem::replace(&mut u(vm)?.session.clipboard.viewer, h);
            win::send(vm, h, 0x308, 0, Value::Int(0), false).map_err(|_| 1235u32)?.ok();
            Ok(old)
        }
        ("ChangeClipboardChain", [remove, next]) => {
            let (remove, next) = (word(*remove)?, word(*next)?);
            let c = &mut u(vm)?.session.clipboard;
            if c.viewer == remove {
                c.viewer = next;
                return Ok(1);
            }
            let viewer = c.viewer;
            if viewer != 0 {
                win::send(vm, viewer, 0x30d, remove, Value::Int(next.into()), false).map_err(|_| 1235u32)?.ok(); // WM_CHANGECBCHAIN
            }
            Ok(0)
        }
        ("GetClipboardViewer", []) => Ok(u(vm)?.session.clipboard.viewer),
        ("AddClipboardFormatListener", [h]) => {
            let h = word(*h)?;
            u(vm)?.window(h)?;
            let l = &mut u(vm)?.session.clipboard.listeners;
            if !l.contains(&h) {
                l.push(h);
            }
            Ok(1)
        }
        ("RemoveClipboardFormatListener", [h]) => {
            let h = word(*h)?;
            let l = &mut u(vm)?.session.clipboard.listeners;
            let n = l.len();
            l.retain(|&x| x != h);
            Ok(u32::from(l.len() != n))
        }
        // ---- menus
        ("InsertMenuA" | "InsertMenuW", [m, pos, flags, id, item]) => {
            let (m, pos, flags, id) = (word(*m)?, word(*pos)?, word(*flags)?, word(*id)?);
            let text_ = if flags & 0x904 != 0 || null(*item) { String::new() } else { text(vm, *item, wide)? };
            let submenu = if flags & 0x10 != 0 { id } else { 0 };
            let bitmap = if flags & 4 != 0 { super::dword(*item).unwrap_or(0) } else { 0 };
            let it = user32::MenuItem { flags: flags & !0x400, id, text: text_, submenu, data: if flags & 0x100 != 0 { super::dword(*item).unwrap_or(0) } else { 0 }, bitmaps: [0, 0, bitmap] };
            let user = u(vm)?;
            let (owner, index) = if pos == u32::MAX && flags & 0x400 != 0 {
                (m, user.menu(m)?.items.len())
            } else {
                match user.find_item(m, pos, flags & 0x400 != 0) {
                    Some(x) => x,
                    None if flags & 0x400 != 0 => (m, user.menu(m)?.items.len()),
                    None => (m, user.menu(m)?.items.len()),
                }
            };
            user.menu(owner)?.items.insert(index, it);
            Ok(1)
        }
        ("InsertMenuItemA" | "InsertMenuItemW", [m, item, by_pos, info]) => {
            let (m, item, by_pos) = (word(*m)?, word(*item)?, word(*by_pos)? != 0);
            let mut it = user32::MenuItem::default();
            apply_item_info(vm, *info, wide, &mut it)?;
            let user = u(vm)?;
            let (owner, index) = user.find_item(m, item, by_pos).unwrap_or((m, user.menu(m)?.items.len()));
            user.menu(owner)?.items.insert(index, it);
            Ok(1)
        }
        ("ModifyMenuA" | "ModifyMenuW", [m, pos, flags, id, item]) => {
            let (m, pos, flags, id) = (word(*m)?, word(*pos)?, word(*flags)?, word(*id)?);
            let text_ = if flags & 0x904 != 0 || null(*item) { String::new() } else { text(vm, *item, wide)? };
            let user = u(vm)?;
            let (owner, index) = user.find_item(m, pos, flags & 0x400 != 0).ok_or(1456u32)?;
            let old_sub = user.menu(owner)?.items[index].submenu;
            let it = &mut user.menu(owner)?.items[index];
            it.flags = flags & !0x400;
            it.id = id;
            it.text = text_;
            it.submenu = if flags & 0x10 != 0 { id } else { 0 };
            if flags & 4 != 0 {
                it.bitmaps[2] = super::dword(*item).unwrap_or(0);
            }
            if old_sub != 0 && old_sub != it.submenu {
                user.destroy_menu(old_sub);
            }
            Ok(1)
        }
        ("RemoveMenu", [m, pos, flags]) => {
            let (m, pos, flags) = (word(*m)?, word(*pos)?, word(*flags)?);
            let user = u(vm)?;
            let (owner, index) = user.find_item(m, pos, flags & 0x400 != 0).ok_or(1456u32)?;
            // the submenu survives RemoveMenu (unlike DeleteMenu)
            user.menu(owner)?.items.remove(index);
            Ok(1)
        }
        ("ChangeMenuA" | "ChangeMenuW", [m, cmd, item, insert, flags]) => {
            // MF_APPEND 0x100, MF_DELETE 0x200, MF_CHANGE 0x80, MF_REMOVE 0x1000, default insert
            let flags = word(*flags)?;
            let form = vm.str_new(b"l");
            let suffix = if wide { "W" } else { "A" };
            let (n, call): (String, Vec<Value>) = if flags & 0x100 != 0 {
                (format!("AppendMenu{suffix}"), vec![*m, Value::Int(i64::from(flags & !0x100)), *insert, *item])
            } else if flags & 0x200 != 0 {
                ("DeleteMenu".into(), vec![*m, *cmd, Value::Int(i64::from(flags & 0x400))])
            } else if flags & 0x1000 != 0 {
                ("RemoveMenu".into(), vec![*m, *cmd, Value::Int(i64::from(flags & 0x400))])
            } else if flags & 0x80 != 0 {
                (format!("ModifyMenu{suffix}"), vec![*m, *cmd, Value::Int(i64::from(flags & !0x80)), *insert, *item])
            } else {
                (format!("InsertMenu{suffix}"), vec![*m, *cmd, Value::Int(i64::from(flags)), *insert, *item])
            };
            let r = if n.starts_with("AppendMenu") || n == "DeleteMenu" {
                win::invoke(vm, &n, form, &call)
            } else {
                invoke(vm, &n, form, &call)
            };
            Ok(r.ok().and_then(super::dword).unwrap_or(0))
        }
        ("GetMenuItemInfoA" | "GetMenuItemInfoW", [m, item, by_pos, info]) => {
            let (m, item, by_pos) = (word(*m)?, word(*item)?, word(*by_pos)? != 0);
            let user = u(vm)?;
            let (owner, index) = user.find_item(m, item, by_pos).ok_or(1456u32)?;
            let it = user.menu(owner)?.items[index].clone();
            menu_item_info_out(vm, *info, wide, &it).map(|_| 1)
        }
        ("GetMenuStringA" | "GetMenuStringW", [m, item, buf, cap, flags]) => {
            let (m, item, flags) = (word(*m)?, word(*item)?, word(*flags)?);
            let user = u(vm)?;
            let (owner, index) = user.find_item(m, item, flags & 0x400 != 0).ok_or(1456u32)?;
            let t = user.menu(owner)?.items[index].text.clone();
            put_counted(vm, *buf, &t, word(*cap)?, wide)
        }
        ("SetMenuDefaultItem", [m, item, by_pos]) => {
            let (m, item, by_pos) = (word(*m)?, word(*item)?, word(*by_pos)? != 0);
            let user = u(vm)?;
            let menu = user.menu(m)?;
            menu.items.iter_mut().for_each(|i| i.flags &= !0x1000);
            if item == u32::MAX {
                return Ok(1);
            }
            let idx = if by_pos { (item as usize) < menu.items.len() } else { menu.items.iter().any(|i| i.id == item) };
            if !idx {
                return Err(1456);
            }
            let i = if by_pos { item as usize } else { menu.items.iter().position(|i| i.id == item).unwrap() };
            menu.items[i].flags |= 0x1000;
            Ok(1)
        }
        ("GetMenuDefaultItem", [m, by_pos, _flags]) => {
            let (m, by_pos) = (word(*m)?, word(*by_pos)? != 0);
            let menu = u(vm)?.menu(m)?;
            let found = menu.items.iter().position(|i| i.flags & 0x1000 != 0).ok_or(1456u32)?;
            Ok(if by_pos { found as u32 } else { menu.items[found].id })
        }
        ("CheckMenuRadioItem", [m, first, last, check, flags]) => {
            let (m, first, last, check, flags) = (word(*m)?, word(*first)?, word(*last)?, word(*check)?, word(*flags)?);
            let by_pos = flags & 0x400 != 0;
            let user = u(vm)?;
            let (owner, a) = user.find_item(m, first, by_pos).ok_or(1456u32)?;
            let (_, b) = user.find_item(m, last, by_pos).ok_or(1456u32)?;
            let (_, c) = user.find_item(m, check, by_pos).ok_or(1456u32)?;
            let menu = user.menu(owner)?;
            for i in a.min(b)..=a.max(b) {
                if i == c {
                    menu.items[i].flags |= 0x208;
                } else {
                    menu.items[i].flags &= !0x8;
                }
            }
            Ok(1)
        }
        ("SetMenuInfo" | "GetMenuInfo", [m, info]) => {
            let m = word(*m)?;
            let b = read_bytes(vm, *info, 28)?;
            if w32(&b, 0) != 28 {
                return Err(INVALID_PARAMETER);
            }
            let mask = w32(&b, 4);
            let menu = u(vm)?.menu(m)?;
            let target = *info;
            if name == "SetMenuInfo" {
                let fields = [(0x10, 0usize), (1, 1), (2, 2), (4, 3), (8, 4)];
                for (bit, slot) in fields {
                    if mask & bit != 0 {
                        menu.info[slot] = w32(&b, 8 + slot * 4);
                    }
                }
                // MIM_APPLYTOSUBMENUS 0x80000000
                if mask & 0x8000_0000 != 0 {
                    let subs: Vec<u32> = menu.items.iter().map(|i| i.submenu).filter(|&s| s != 0).collect();
                    let info = menu.info;
                    for s in subs {
                        if let Ok(x) = u(vm)?.menu(s) {
                            x.info = info;
                        }
                    }
                }
                Ok(1)
            } else {
                let mi = menu.info;
                let mut out = b.clone();
                for (bit, slot) in [(0x10, 0usize), (1, 1), (2, 2), (4, 3), (8, 4)] {
                    if mask & bit != 0 {
                        out[8 + slot * 4..12 + slot * 4].copy_from_slice(&mi[slot].to_le_bytes());
                    }
                }
                store(vm, target, &out).then_some(1).ok_or(998)
            }
        }
        ("SetMenuItemBitmaps", [m, pos, flags, unchecked, checked]) => {
            let (m, pos, flags) = (word(*m)?, word(*pos)?, word(*flags)?);
            let user = u(vm)?;
            let (owner, index) = user.find_item(m, pos, flags & 0x400 != 0).ok_or(1456u32)?;
            let it = &mut user.menu(owner)?.items[index];
            it.bitmaps[0] = word(*checked)?;
            it.bitmaps[1] = word(*unchecked)?;
            Ok(1)
        }
        ("GetMenuCheckMarkDimensions", []) => Ok(15 << 16 | 15),
        ("HiliteMenuItem", [h, m, item, flags]) => {
            let (_h, m, item, flags) = (word(*h)?, word(*m)?, word(*item)?, word(*flags)?);
            let user = u(vm)?;
            let (owner, index) = user.find_item(m, item, flags & 0x400 != 0).ok_or(1456u32)?;
            let it = &mut user.menu(owner)?.items[index];
            if flags & 0x80 != 0 { it.flags |= 0x80 } else { it.flags &= !0x80 }
            Ok(1)
        }
        ("IsMenu", [m]) => Ok(u32::from(u(vm)?.menus.contains_key(&word(*m)?))),
        ("MenuItemFromPoint", [h, m, pt_x, pt_y]) => {
            let (h, m) = (word(*h)?, word(*m)?);
            let pt = [signed(*pt_x)?, signed(*pt_y)?];
            let items = u(vm)?.menu(m)?.items.clone();
            let origin = if h != 0 { u(vm)?.client_origin(h)? } else { [0, 0] };
            let width = |t: &str| t.replace('&', "").chars().count() as i32 * 8 + 12;
            let top = origin[1] - metrics::MENU;
            let mut x = origin[0];
            for (i, it) in items.iter().enumerate() {
                let wdt = width(&it.text);
                if pt[0] >= x && pt[0] < x + wdt && pt[1] >= top && pt[1] < origin[1] {
                    return Ok(i as u32);
                }
                x += wdt;
            }
            Ok(u32::MAX)
        }
        ("GetMenuBarInfo", [h, id, item, p]) => {
            let (h, id, item) = (word(*h)?, signed(*id)?, word(*item)?);
            let b = read_bytes(vm, *p, 4)?;
            if w32(&b, 0) != 32 {
                return Err(INVALID_PARAMETER);
            }
            // OBJID_MENU (-3): the menu bar
            if id != -3 {
                return Err(INVALID_PARAMETER);
            }
            let m = u(vm)?.window(h)?.menu;
            if m == 0 {
                return Err(1401);
            }
            let items = u(vm)?.menu(m)?.items.clone();
            let origin = u(vm)?.client_origin(h)?;
            let width = |t: &str| t.replace('&', "").chars().count() as i32 * 8 + 12;
            let top = origin[1] - metrics::MENU;
            let rect = if item == 0 {
                let c = u(vm)?.client_rect(h)?;
                [origin[0], top, origin[0] + c[2], origin[1]]
            } else {
                let i = item as usize - 1;
                if i >= items.len() {
                    return Err(INVALID_PARAMETER);
                }
                let x: i32 = origin[0] + items[..i].iter().map(|t| width(&t.text)).sum::<i32>();
                [x, top, x + width(&items[i].text), origin[1]]
            };
            let mut out = bytes_of(&[32]);
            out.extend(bytes_of(&rect.map(|v| v as u32)));
            out.extend(bytes_of(&[m, 0, 0]));
            store(vm, *p, &out).then_some(1).ok_or(998)
        }
        ("EndMenu", []) => Ok(1),
        ("LoadMenuIndirectA" | "LoadMenuIndirectW", [p]) => {
            let a = super::dword(*p).ok_or(INVALID_PARAMETER)?;
            let mut data = vec![0u8; 0x4000];
            let mem = &mut state(vm).map_err(|_| 8u32)?.win32_memory;
            let mut n = data.len();
            while n > 0 && mem.read(a, &mut data[..n]).is_err() {
                n /= 2;
            }
            data.truncate(n);
            let user = u(vm)?;
            let m = user.create_menu()?;
            let mut at = 4;
            win::parse_menu(&data, &mut at, user, m)?;
            Ok(m)
        }
        ("SetMenuContextHelpId", [m, id]) => {
            u(vm)?.menu(word(*m)?)?.help = word(*id)?;
            Ok(1)
        }
        ("GetMenuContextHelpId", [m]) => Ok(u(vm)?.menu(word(*m)?)?.help),
        ("CalcMenuBar" | "PaintMenuBar", _) => Err(NOT_IMPLEMENTED),
        ("MenuWindowProcA" | "MenuWindowProcW", [h, _w, m, wp, lp]) => {
            let r = win::default_message(vm, word(*h)?, word(*m)?, word(*wp)?, *lp, wide).map_err(|_| 1235u32)?;
            r
        }
        ("SetSystemMenu", [h, m]) => {
            let (h, m) = (word(*h)?, word(*m)?);
            u(vm)?.menu(m)?;
            u(vm)?.window_mut(h)?.system_menu = m;
            Ok(1)
        }
        // ---- accelerators
        ("CreateAcceleratorTableA" | "CreateAcceleratorTableW", [p, n]) => {
            let n = signed(*n)?;
            if n <= 0 {
                return Err(INVALID_PARAMETER);
            }
            let b = read_bytes(vm, *p, n as usize * 6)?;
            let entries: Vec<user32::Accelerator> = b.chunks_exact(6).map(|e| user32::Accelerator { flags: e[0] & 0x7f, key: u16::from_le_bytes([e[2], e[3]]), cmd: u16::from_le_bytes([e[4], e[5]]) }).collect();
            let user = u(vm)?;
            let h = 0x0004_0000 + (user.accelerators.keys().next_back().copied().unwrap_or(0x0004_0000) & 0xffff) + 2;
            user.accelerators.insert(h, entries);
            Ok(h)
        }
        ("CopyAcceleratorTableA" | "CopyAcceleratorTableW", [h, p, n]) => {
            let entries = u(vm)?.accelerators.get(&word(*h)?).ok_or(INVALID_HANDLE)?.iter().map(|a| (a.flags, a.key, a.cmd)).collect::<Vec<_>>();
            if null(*p) {
                return Ok(entries.len() as u32);
            }
            let n = (word(*n)? as usize).min(entries.len());
            let mut out = Vec::new();
            for (i, (f, k, c)) in entries[..n].iter().enumerate() {
                out.push(*f | if i + 1 == n { 0x80 } else { 0 } & 0);
                out.push(0);
                out.extend_from_slice(&k.to_le_bytes());
                out.extend_from_slice(&c.to_le_bytes());
            }
            store(vm, *p, &out).then_some(n as u32).ok_or(998)
        }
        ("DestroyAcceleratorTable", [h]) => Ok(u32::from(u(vm)?.accelerators.remove(&word(*h)?).is_some())),
        // ---- display
        ("ChangeDisplaySettingsA" | "ChangeDisplaySettingsW" | "ChangeDisplaySettingsExA" | "ChangeDisplaySettingsExW", _) => {
            let ex = name.contains("Ex");
            let (dm, flags) = if ex { (args[1], word(args[3])?) } else { (args[0], word(args[1])?) };
            if ex && !null(args[0]) {
                let dev = text(vm, args[0], wide)?;
                if !dev.eq_ignore_ascii_case("\\\\.\\DISPLAY1") {
                    return Ok((-5i32) as u32); // DISP_CHANGE_BADPARAM
                }
            }
            if null(dm) {
                // back to the registry (host) mode
                if flags & 2 == 0 {
                    change_mode(vm, None)?;
                }
                return Ok(0);
            }
            let (fields, [bpp, w, h, hz]) = read_devmode(vm, dm, wide)?;
            let host = host_mode(vm)?;
            let current = u(vm)?.session.display_mode.unwrap_or(host);
            let mode = DisplayMode {
                width: if fields & 0x8_0000 != 0 { w } else { current.width },
                height: if fields & 0x10_0000 != 0 { h } else { current.height },
                bpp: if fields & 0x4_0000 != 0 { bpp } else { current.bpp },
                frequency: if fields & 0x40_0000 != 0 && hz > 1 { hz } else { 60 },
            };
            if !display_modes([host.width, host.height]).contains(&mode) {
                return Ok((-2i32) as u32); // DISP_CHANGE_BADMODE
            }
            if flags & 2 == 0 {
                change_mode(vm, if mode == host { None } else { Some(mode) })?;
            }
            Ok(0)
        }
        ("EnumDisplaySettingsA" | "EnumDisplaySettingsW" | "EnumDisplaySettingsExA" | "EnumDisplaySettingsExW", [dev, i, dm, ..]) => {
            if !null(*dev) {
                let d = text(vm, *dev, wide)?;
                if !d.eq_ignore_ascii_case("\\\\.\\DISPLAY1") {
                    return Err(INVALID_PARAMETER);
                }
            }
            let i = word(*i)?;
            let host = host_mode(vm)?;
            let mode = match i {
                0xffff_ffff => u(vm)?.session.display_mode.unwrap_or(host),
                0xffff_fffe => host,
                n => match display_modes([host.width, host.height]).get(n as usize) {
                    Some(m) => *m,
                    None => return Err(18), // ERROR_NO_MORE_FILES
                },
            };
            let o = if wide { 32 } else { 0 };
            let head = read_bytes(vm, *dm, 40 + o)?;
            let extra = usize::from(u16::from_le_bytes([head[38 + o], head[39 + o]]));
            let size = if wide { 220 } else { 156 };
            let mut b = devmode(mode, wide, size);
            b[38 + o..40 + o].copy_from_slice(&(extra as u16).to_le_bytes());
            store(vm, *dm, &b).then_some(1).ok_or(998)
        }
        ("EnumDisplayDevicesA" | "EnumDisplayDevicesW", [dev, i, p, _flags]) => {
            let i = word(*i)?;
            let parent = if null(*dev) { None } else { Some(text(vm, *dev, wide)?) };
            let (n, s, flags, id) = match (&parent, i) {
                (None, 0) => ("\\\\.\\DISPLAY1", "CrySirror Display Adapter", 0x5u32, "PCI\\VEN_0000&DEV_0000"),
                (Some(p), 0) if p.eq_ignore_ascii_case("\\\\.\\DISPLAY1") => ("\\\\.\\DISPLAY1\\Monitor0", "Generic PnP Monitor", 0x3, "MONITOR\\Default_Monitor"),
                _ => return Ok(0),
            };
            let len = if wide { 840 } else { 424 };
            let cb = w32(&read_bytes(vm, *p, 4)?, 0) as usize;
            if cb < 4 + 32 * if wide { 2 } else { 1 } {
                return Err(INVALID_PARAMETER);
            }
            let mut b = vec![0u8; len];
            b[..4].copy_from_slice(&(cb as u32).to_le_bytes());
            let k = if wide { 2 } else { 1 };
            let put = |b: &mut Vec<u8>, at: usize, t: &str, max: usize| {
                let e = encode(t, wide);
                let n = e.len().min((max - 1) * k);
                b[at..at + n].copy_from_slice(&e[..n]);
            };
            put(&mut b, 4, n, 32);
            put(&mut b, 4 + 32 * k, s, 128);
            b[4 + 160 * k..8 + 160 * k].copy_from_slice(&flags.to_le_bytes());
            put(&mut b, 8 + 160 * k, id, 128);
            b.truncate(cb.min(len));
            store(vm, *p, &b).then_some(1).ok_or(998)
        }
        ("MonitorFromRect", [_r, _flags]) => Ok(0x0001_0001),
        ("GetDisplayConfigBufferSizes", [_flags, paths, modes]) => {
            put32(vm, *paths, 1)?;
            put32(vm, *modes, 2)?;
            Ok(0)
        }
        ("QueryDisplayConfig", [flags, np, paths, nm, modes, topology]) => {
            let _ = flags;
            let (cp, cm) = (u32::from_le_bytes(read_fixed(vm, *np).ok_or(998u32)?), u32::from_le_bytes(read_fixed(vm, *nm).ok_or(998u32)?));
            if cp < 1 || cm < 2 {
                return Ok(INSUFFICIENT_BUFFER);
            }
            let m = u(vm)?.session.display_mode.unwrap_or(host_mode(vm)?);
            // DISPLAYCONFIG_PATH_INFO (72): source (adapter LUID, id, mode index, flags), target (...), flags
            let mut path = vec![0u8; 72];
            path[12..16].copy_from_slice(&0u32.to_le_bytes());
            path[16..20].copy_from_slice(&1u32.to_le_bytes()); // DISPLAYCONFIG_SOURCE_IN_USE
            path[28..32].copy_from_slice(&1u32.to_le_bytes());
            path[32..36].copy_from_slice(&1u32.to_le_bytes()); // target mode index
            path[36..40].copy_from_slice(&15u32.to_le_bytes()); // outputTechnology: INTERNAL... DISPLAYPORT_EMBEDDED
            path[40..44].copy_from_slice(&1u32.to_le_bytes()); // rotation IDENTITY
            path[44..48].copy_from_slice(&1u32.to_le_bytes()); // scaling IDENTITY
            path[48..52].copy_from_slice(&m.frequency.to_le_bytes());
            path[52..56].copy_from_slice(&1u32.to_le_bytes());
            path[56..60].copy_from_slice(&1u32.to_le_bytes()); // scanLineOrdering PROGRESSIVE
            path[60..64].copy_from_slice(&1u32.to_le_bytes()); // targetAvailable
            path[64..68].copy_from_slice(&1u32.to_le_bytes()); // statusFlags IN_USE
            path[68..72].copy_from_slice(&1u32.to_le_bytes()); // DISPLAYCONFIG_PATH_ACTIVE
            // DISPLAYCONFIG_MODE_INFO (64): infoType, id, adapter LUID, union
            let mut src = vec![0u8; 64];
            src[..4].copy_from_slice(&1u32.to_le_bytes());
            src[16..20].copy_from_slice(&m.width.to_le_bytes());
            src[20..24].copy_from_slice(&m.height.to_le_bytes());
            src[24..28].copy_from_slice(&(if m.bpp == 8 { 1u32 } else if m.bpp == 16 { 2 } else { 4 }).to_le_bytes());
            let mut tgt = vec![0u8; 64];
            tgt[..4].copy_from_slice(&2u32.to_le_bytes());
            tgt[4..8].copy_from_slice(&1u32.to_le_bytes());
            tgt[16..24].copy_from_slice(&(u64::from(m.width) * u64::from(m.height) * u64::from(m.frequency)).to_le_bytes());
            tgt[24..28].copy_from_slice(&m.frequency.to_le_bytes());
            tgt[28..32].copy_from_slice(&1u32.to_le_bytes());
            store(vm, *paths, &path);
            src.extend(tgt);
            store(vm, *modes, &src);
            put32(vm, *np, 1)?;
            put32(vm, *nm, 2)?;
            put32(vm, *topology, 1)?; // DISPLAYCONFIG_TOPOLOGY_INTERNAL
            Ok(0)
        }
        ("DisplayConfigGetDeviceInfo", [p]) => {
            // DISPLAYCONFIG_DEVICE_INFO_HEADER: type, size, adapter LUID, id
            let b = read_bytes(vm, *p, 20)?;
            let (kind, size) = (w32(&b, 0), w32(&b, 4) as usize);
            let mut out = read_bytes(vm, *p, size.max(20))?;
            match kind {
                1 => {
                    // SOURCE_NAME: viewGdiDeviceName[32]
                    let n = encode("\\\\.\\DISPLAY1", true);
                    out[20..20 + n.len()].copy_from_slice(&n);
                }
                2 => {
                    // TARGET_NAME: flags, outputTechnology, EDID ids, connector, monitorFriendlyDeviceName[64]
                    let n = encode("Generic PnP Monitor", true);
                    if out.len() >= 36 + n.len() {
                        out[36..36 + n.len()].copy_from_slice(&n);
                    }
                }
                _ => return Ok(INVALID_PARAMETER),
            }
            store(vm, *p, &out);
            Ok(0)
        }
        ("DisplayConfigSetDeviceInfo" | "SetDisplayConfig", _) => Ok(ACCESS_DENIED),
        ("GetAutoRotationState", [p]) => put32(vm, *p, 0x8).map(|_| 1), // AR_NOSENSOR
        ("GetDisplayAutoRotationPreferences", [p]) => put32(vm, *p, 0).map(|_| 1),
        ("SetDisplayAutoRotationPreferences", [_o]) => Ok(1),
        // ---- DPI: one 96-DPI monitor
        ("GetDpiForWindow", [h]) => u(vm)?.window(word(*h)?).map(|_| screen_dc_dpi()),
        ("GetDpiForSystem", []) => Ok(96),
        ("GetSystemDpiForProcess", [_p]) => Ok(96),
        ("GetSystemMetricsForDpi", [i, dpi]) => {
            let (i, dpi) = (word(*i)?, word(*dpi)?);
            let user = u(vm)?;
            let v = metrics::system_metric(i, user.screen, user.work);
            Ok(if matches!(i, 0 | 1 | 16 | 17 | 61 | 62 | 78 | 79) { v as u32 } else { (i64::from(v) * i64::from(dpi) / 96) as i32 as u32 })
        }
        ("SystemParametersInfoForDpi", [action, param, pv, ini, _dpi]) => {
            let form = vm.str_new(b"l");
            let r = win::invoke(vm, "SystemParametersInfoW", form, &[*action, *param, *pv, *ini]).map_err(|_| 1235u32)?;
            Ok(super::dword(r).unwrap_or(0))
        }
        ("AdjustWindowRectExForDpi", [r, style, menu, ex, _dpi]) => {
            let form = vm.str_new(b"l");
            let v = win::invoke(vm, "AdjustWindowRectEx", form, &[*r, *style, *menu, *ex]).map_err(|_| 1235u32)?;
            Ok(super::dword(v).unwrap_or(0))
        }
        ("SetProcessDPIAware", []) => {
            u(vm)?.session.dpi_awareness = 0xffff_fffe;
            Ok(1)
        }
        ("IsProcessDPIAware", []) => Ok(u32::from(u(vm)?.session.dpi_awareness != 0xffff_ffff && u(vm)?.session.dpi_awareness != 0xffff_fffb)),
        ("SetProcessDpiAwarenessContext", [c]) => {
            let c = dpi_context(word(*c)?).ok_or(INVALID_PARAMETER)?;
            u(vm)?.session.dpi_awareness = c;
            Ok(1)
        }
        ("GetDpiAwarenessContextForProcess", [_p]) => Ok(u(vm)?.session.dpi_awareness),
        ("GetThreadDpiAwarenessContext", []) => Ok(u(vm)?.session.thread_dpi),
        ("SetThreadDpiAwarenessContext", [c]) => {
            let c = dpi_context(word(*c)?).ok_or(INVALID_PARAMETER)?;
            Ok(std::mem::replace(&mut u(vm)?.session.thread_dpi, c))
        }
        ("GetWindowDpiAwarenessContext", [h]) => {
            u(vm)?.window(word(*h)?)?;
            Ok(u(vm)?.session.dpi_awareness)
        }
        ("AreDpiAwarenessContextsEqual", [a, b]) => Ok(u32::from(dpi_context(word(*a)?).is_some() && dpi_context(word(*a)?) == dpi_context(word(*b)?))),
        ("IsValidDpiAwarenessContext", [c]) => Ok(u32::from(dpi_context(word(*c)?).is_some())),
        ("GetAwarenessFromDpiAwarenessContext", [c]) => Ok(match dpi_context(word(*c)?) {
            Some(0xffff_ffff | 0xffff_fffb) => 0,
            Some(0xffff_fffe) => 1,
            Some(_) => 2,
            None => u32::MAX,
        }),
        ("GetDpiFromDpiAwarenessContext", [c]) => Ok(match dpi_context(word(*c)?) {
            Some(0xffff_fffe) | Some(0xffff_ffff) | Some(0xffff_fffb) => 96,
            _ => 0,
        }),
        ("EnableNonClientDpiScaling", [h]) => u(vm)?.window(word(*h)?).map(|_| 1),
        ("SetThreadDpiHostingBehavior", [_b]) => Ok(0),
        ("GetThreadDpiHostingBehavior" | "GetWindowDpiHostingBehavior", _) => Ok(0),
        ("GetProcessDpiAwarenessInternal", [_p, out]) => {
            let a = match u(vm)?.session.dpi_awareness { 0xffff_ffff | 0xffff_fffb => 0, 0xffff_fffe => 1, _ => 2 };
            put32(vm, *out, a).map(|_| 1)
        }
        ("SetProcessDpiAwarenessInternal", [a]) => {
            let c = match word(*a)? { 0 => 0xffff_ffff, 1 => 0xffff_fffe, 2 => 0xffff_fffd, _ => return Err(INVALID_PARAMETER) };
            u(vm)?.session.dpi_awareness = c;
            Ok(1)
        }
        ("GetDpiForMonitorInternal", [_m, _t, x, y]) => {
            put32(vm, *x, 96)?;
            put32(vm, *y, 96).map(|_| 1)
        }
        ("GetSysColors", _) => Err(NOT_IMPLEMENTED),
        ("SetSysColors" | "SetSysColorsTemp", [n, idx, colors, ..]) => {
            let n = signed(*n)?;
            if n <= 0 {
                return Ok(1);
            }
            let ids = read_bytes(vm, *idx, n as usize * 4)?;
            let cs = read_bytes(vm, *colors, n as usize * 4)?;
            for i in 0..n as usize {
                u(vm)?.session.sys_colors.insert(w32(&ids, i * 4), w32(&cs, i * 4) & 0xff_ffff);
            }
            let tops = u(vm)?.z_order(0);
            for h in tops {
                let _ = u(vm)?.post(Msg { hwnd: h, message: 0x15, ..Default::default() }); // WM_SYSCOLORCHANGE
            }
            Ok(1)
        }
        // ---- window stations and desktops
        ("OpenDesktopA" | "OpenDesktopW", [n, _flags, _inherit, _access]) => {
            let n = text(vm, *n, wide)?;
            let s = &u(vm)?.session;
            s.desktops.iter().find(|(_, d)| d.eq_ignore_ascii_case(&n)).map(|(&h, _)| h).ok_or(2)
        }
        ("OpenInputDesktop", _) | ("GetInputDesktop", _) => Ok(user32::extra::DESKTOP_HANDLE),
        ("CloseDesktop" | "CloseWindowStation", [h]) => {
            let h = word(*h)?;
            let s = &mut u(vm)?.session;
            if h == user32::extra::DESKTOP_HANDLE || h == user32::extra::STATION_HANDLE {
                return Ok(1);
            }
            let removed = if name == "CloseDesktop" { s.desktops.remove(&h) } else { s.stations.remove(&h) };
            removed.map(|_| 1).ok_or(INVALID_HANDLE)
        }
        ("CreateDesktopA" | "CreateDesktopW" | "CreateDesktopExA" | "CreateDesktopExW", [n, ..]) => {
            let n = text(vm, *n, wide)?;
            if n.is_empty() || n.contains('\\') {
                return Err(INVALID_PARAMETER);
            }
            let s = &mut u(vm)?.session;
            if let Some((&h, _)) = s.desktops.iter().find(|(_, d)| d.eq_ignore_ascii_case(&n)) {
                return Ok(h);
            }
            let h = s.handle(0x0000_0100);
            s.desktops.insert(h, n);
            Ok(h)
        }
        ("SwitchDesktop" | "SwitchDesktopWithFade", [h, ..]) => {
            // only the default desktop can be displayed
            if word(*h)? == user32::extra::DESKTOP_HANDLE { Ok(1) } else { Err(ACCESS_DENIED) }
        }
        ("GetThreadDesktop", [tid]) => {
            let _ = word(*tid)?;
            Ok(user32::extra::DESKTOP_HANDLE)
        }
        ("SetThreadDesktop", [h]) => {
            let h = word(*h)?;
            if h == user32::extra::DESKTOP_HANDLE {
                Ok(1)
            } else if u(vm)?.session.desktops.contains_key(&h) {
                // the thread owns windows on the current desktop
                Err(170) // ERROR_BUSY
            } else {
                Err(INVALID_HANDLE)
            }
        }
        ("OpenWindowStationA" | "OpenWindowStationW", [n, _inherit, _access]) => {
            let n = text(vm, *n, wide)?;
            let s = &u(vm)?.session;
            s.stations.iter().find(|(_, d)| d.eq_ignore_ascii_case(&n)).map(|(&h, _)| h).ok_or(2)
        }
        ("CreateWindowStationA" | "CreateWindowStationW", [n, ..]) => {
            let n = if null(*n) { format!("Service-0x0-{:x}$", u(vm)?.session.next_handle) } else { text(vm, *n, wide)? };
            let s = &mut u(vm)?.session;
            if let Some((&h, _)) = s.stations.iter().find(|(_, d)| d.eq_ignore_ascii_case(&n)) {
                return Ok(h);
            }
            let h = s.handle(0x0000_0200);
            s.stations.insert(h, n);
            Ok(h)
        }
        ("SetProcessWindowStation", [h]) => {
            if word(*h)? == user32::extra::STATION_HANDLE { Ok(1) } else { Err(ACCESS_DENIED) }
        }
        ("GetUserObjectSecurity", [h, _si, sd, len, needed]) => {
            let h = word(*h)?;
            let s = &u(vm)?.session;
            if !s.desktops.contains_key(&h) && !s.stations.contains_key(&h) {
                return Err(INVALID_HANDLE);
            }
            // a self-relative descriptor with no owner, group or DACL
            let desc = [1u8, 0, 0x00, 0x80, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
            put32(vm, *needed, desc.len() as u32)?;
            if (word(*len)? as usize) < desc.len() {
                return Err(INSUFFICIENT_BUFFER);
            }
            store(vm, *sd, &desc).then_some(1).ok_or(998)
        }
        ("SetUserObjectSecurity", _) => Err(ACCESS_DENIED),
        ("SetUserObjectInformationA" | "SetUserObjectInformationW", [h, index, _info, _len]) => {
            let h = word(*h)?;
            let s = &u(vm)?.session;
            if !s.desktops.contains_key(&h) && !s.stations.contains_key(&h) {
                return Err(INVALID_HANDLE);
            }
            // UOI_FLAGS (1) and UOI_TIMERPROC_EXCEPTION_SUPPRESSION (7)
            if matches!(word(*index)?, 1 | 7) { Ok(1) } else { Err(INVALID_PARAMETER) }
        }
        ("CheckDesktopByThreadId" | "ResolveDesktopForWOW", _) => Err(ACCESS_DENIED),
        ("GetDesktopID", _) => Err(NOT_IMPLEMENTED),
        ("IsThreadDesktopComposited", []) => Ok(1),
        // ---- session
        ("LockWorkStation", []) => Err(NOT_SUPPORTED),
        ("GetGuiResources", [p, flags]) => {
            let (p, flags) = (word(*p)?, word(*flags)?);
            if p != 0xffff_ffff && p != process::PROCESS_ID && !state(vm).map_err(|_| 8u32)?.kernel.process_handle_kind(p).is_some() {
                return Err(INVALID_HANDLE);
            }
            let ui = &state(vm).map_err(|_| 8u32)?.win32_ui;
            Ok(match flags {
                0 | 2 => ui.gdi.count() as u32,
                1 | 4 => (ui.user.windows.len() + ui.user.menus.len() + ui.user.accelerators.len()) as u32,
                _ => return Err(INVALID_PARAMETER),
            })
        }
        ("SetLastErrorEx", [code, _kind]) => {
            state(vm).map_err(|_| 8u32)?.wininet.set_last_error(word(*code)?);
            Ok(0)
        }
        ("SetDebugErrorLevel", [_l]) => Ok(0),
        ("GetAppCompatFlags" | "GetAppCompatFlags2", _) => Ok(0),
        ("IsProcess16Bit" | "IsImmersiveProcess", _) => Ok(0),
        ("GetProcessUIContextInformation", [_p, out]) => {
            // PROCESS_UICONTEXT_DESKTOP (0)
            store(vm, *out, &bytes_of(&[0, 0])).then_some(1).ok_or(998)
        }
        ("UserHandleGrantAccess", [h, _job, _grant]) => {
            u(vm)?.window(word(*h)?)?;
            Ok(1)
        }
        ("RegisterDeviceNotificationA" | "RegisterDeviceNotificationW" | "RegisterPowerSettingNotification" | "RegisterSuspendResumeNotification", [h, ..]) => {
            let h = word(*h)?;
            let s = &mut u(vm)?.session;
            let n = s.handle(0x0009_0000);
            s.registered_notifications.insert(n, h);
            Ok(n)
        }
        ("UnregisterDeviceNotification" | "UnregisterPowerSettingNotification" | "UnregisterSuspendResumeNotification", [n]) => {
            u(vm)?.session.registered_notifications.remove(&word(*n)?).map(|_| 1).ok_or(INVALID_HANDLE)
        }
        ("RegisterShellHookWindow" | "DeregisterShellHookWindow", [h]) => u(vm)?.window(word(*h)?).map(|_| 1),
        ("GetProcessDefaultLayout", [p]) => {
            let l = u(vm)?.session.layout;
            put32(vm, *p, l).map(|_| 1)
        }
        ("SetProcessDefaultLayout", [l]) => {
            let l = word(*l)?;
            if l & !1 != 0 {
                return Err(INVALID_PARAMETER);
            }
            u(vm)?.session.layout = l;
            Ok(1)
        }
        ("DisableProcessWindowsGhosting", []) => {
            u(vm)?.session.ghosting = false;
            Ok(0)
        }
        // no sound scheme is installed: the call succeeds silently, as on Windows
        ("MessageBeep", [_kind]) => Ok(1),
        ("SoundSentry", []) => Ok(u32::from(u(vm)?.session.sound_sentry)),
        ("AllowForegroundActivation", []) => Ok(1),
        ("CheckDBCSEnabledExt", []) => Ok(1),
        ("IsSETEnabled", []) => Ok(0),
        ("RegisterForTooltipDismissNotification", [h, _flags]) => u(vm)?.window(word(*h)?).map(|_| 1),
        ("UserRealizePalette", [hdc]) => {
            let form = vm.str_new(b"l");
            let r = super::gdi::invoke(vm, "RealizePalette", form, &[*hdc]).map_err(|_| 1235u32)?;
            Ok(super::dword(r).unwrap_or(0))
        }
        ("WINNLSEnableIME", [_h, on]) => Ok(u32::from(std::mem::replace(&mut u(vm)?.session.ime_enabled, word(*on)? != 0))),
        ("WINNLSGetEnableStatus", [_h]) => Ok(u32::from(u(vm)?.session.ime_enabled)),
        ("WINNLSGetIMEHotkey" | "IMPGetIMEA" | "IMPGetIMEW" | "IMPQueryIMEA" | "IMPQueryIMEW" | "IMPSetIMEA" | "IMPSetIMEW" | "SendIMEMessageExA" | "SendIMEMessageExW", _) => Err(NOT_IMPLEMENTED),
        ("wvsprintfA" | "wvsprintfW", [buf, fmt, list]) => {
            // the va_list is a pointer to the 32-bit argument words
            let base = super::dword(*list).unwrap_or(0);
            let mut words = Vec::new();
            for i in 0..32u32 {
                let mut b = [0u8; 4];
                if state(vm).map_err(|_| 8u32)?.win32_memory.read(base + i * 4, &mut b).is_err() {
                    break;
                }
                words.push(Value::Int(u32::from_le_bytes(b).into()));
            }
            let mut call = vec![*buf, *fmt];
            call.extend(words);
            let form = vm.str_new(b"l");
            let r = win::invoke(vm, if wide { "wsprintfW" } else { "wsprintfA" }, form, &call).map_err(|_| 1235u32)?;
            Ok(super::dword(r).unwrap_or(0))
        }
        ("CharNextA", [p]) | ("CharNextExA", [_, p, _]) => {
            let p = *p;
            let a = super::dword(p).ok_or(INVALID_PARAMETER)?;
            let b = read_bytes(vm, p, 2).or_else(|_| read_bytes(vm, p, 1))?;
            Ok(match b[0] {
                0 => a,
                0x81..=0x9f | 0xe0..=0xfc if b.get(1).is_some_and(|&c| c != 0) => a + 2,
                _ => a + 1,
            })
        }
        ("CharNextW", [p]) => {
            let a = super::dword(*p).ok_or(INVALID_PARAMETER)?;
            let b = read_bytes(vm, *p, 2)?;
            Ok(if b == [0, 0] { a } else { a + 2 })
        }
        ("CharPrevA" | "CharPrevW" | "CharPrevExA", _) => {
            let (start, cur) = if name == "CharPrevExA" { (args[1], args[2]) } else { (args[0], args[1]) };
            let (s, c) = (super::dword(start).ok_or(INVALID_PARAMETER)?, super::dword(cur).ok_or(INVALID_PARAMETER)?);
            if c <= s {
                return Ok(s);
            }
            if name == "CharPrevW" {
                return Ok(c - 2);
            }
            // walk lead bytes from the start of the string
            let bytes = read_bytes(vm, start, (c - s) as usize)?;
            let mut i = 0usize;
            let mut prev = 0usize;
            while i < bytes.len() {
                prev = i;
                i += if matches!(bytes[i], 0x81..=0x9f | 0xe0..=0xfc) { 2 } else { 1 };
            }
            Ok(s + prev as u32)
        }
        ("IsCharAlphaA" | "IsCharAlphaW" | "IsCharAlphaNumericA" | "IsCharAlphaNumericW" | "IsCharLowerA" | "IsCharLowerW" | "IsCharUpperA" | "IsCharUpperW", [c]) => {
            let v = word(*c)?;
            let ch = if wide { char::from_u32(v & 0xffff) } else { crysirror_win32::nls::cp932::decode(&[v as u8]).first().and_then(|&u| char::from_u32(u32::from(u))) };
            let Some(ch) = ch else { return Ok(0) };
            Ok(u32::from(match name.trim_end_matches(['A', 'W']) {
                "IsCharAlpha" => ch.is_alphabetic(),
                "IsCharAlphaNumeric" => ch.is_alphanumeric(),
                "IsCharLower" => ch.is_lowercase(),
                _ => ch.is_uppercase(),
            }))
        }
        ("EqualRect", [a, b]) => Ok(u32::from(rect_at(vm, *a)? == rect_at(vm, *b)?)),
        ("OffsetRect", [r, dx, dy]) => {
            let x = rect_at(vm, *r)?;
            let (dx, dy) = (signed(*dx)?, signed(*dy)?);
            put_rect(vm, *r, [x[0] + dx, x[1] + dy, x[2] + dx, x[3] + dy]).map(|_| 1)
        }
        ("UnionRect", [out, a, b]) => {
            let (a, b) = (rect_at(vm, *a)?, rect_at(vm, *b)?);
            let empty = |r: [i32; 4]| r[2] <= r[0] || r[3] <= r[1];
            let r = match (empty(a), empty(b)) {
                (true, true) => [0; 4],
                (true, false) => b,
                (false, true) => a,
                _ => [a[0].min(b[0]), a[1].min(b[1]), a[2].max(b[2]), a[3].max(b[3])],
            };
            put_rect(vm, *out, r)?;
            Ok(u32::from(!empty(r)))
        }
        ("SubtractRect", [out, a, b]) => {
            let (a, b) = (rect_at(vm, *a)?, rect_at(vm, *b)?);
            let mut r = a;
            // only a full-width or full-height overlap shrinks the result
            if b[0] <= a[0] && b[2] >= a[2] {
                if b[1] <= a[1] && b[3] > a[1] {
                    r[1] = b[3].min(a[3]);
                } else if b[3] >= a[3] && b[1] < a[3] {
                    r[3] = b[1].max(a[1]);
                }
            } else if b[1] <= a[1] && b[3] >= a[3] {
                if b[0] <= a[0] && b[2] > a[0] {
                    r[0] = b[2].min(a[2]);
                } else if b[2] >= a[2] && b[0] < a[2] {
                    r[2] = b[0].max(a[0]);
                }
            }
            if r[2] <= r[0] || r[3] <= r[1] {
                r = [0; 4];
            }
            put_rect(vm, *out, r)?;
            Ok(u32::from(r != [0; 4]))
        }
        ("AlignRects", _) => Err(NOT_IMPLEMENTED),
        ("PackDDElParam", [m, lo, hi]) => {
            let (m, lo, hi) = (word(*m)?, word(*lo)?, word(*hi)?);
            // WM_DDE_ACK, ADVISE, DATA and POKE pack two values into a global block
            if matches!(m, 0x3e4 | 0x3e2 | 0x3e5 | 0x3e7) {
                return global_new(vm, &bytes_of(&[lo, hi]));
            }
            Ok((hi & 0xffff) << 16 | (lo & 0xffff))
        }
        ("UnpackDDElParam", [m, lp, lo, hi]) => {
            let (m, lp) = (word(*m)?, word(*lp)?);
            let (a, b) = if matches!(m, 0x3e4 | 0x3e2 | 0x3e5 | 0x3e7) && lp > 0xffff {
                let v = global_bytes(vm, lp)?;
                (w32(&v, 0), w32(&v, 4))
            } else {
                (lp & 0xffff, lp >> 16)
            };
            put32(vm, *lo, a)?;
            put32(vm, *hi, b).map(|_| 1)
        }
        ("FreeDDElParam", [m, lp]) => {
            let (m, lp) = (word(*m)?, word(*lp)?);
            if matches!(m, 0x3e4 | 0x3e2 | 0x3e5 | 0x3e7) && lp > 0xffff {
                let b = state(vm).map_err(|_| 8u32)?;
                let hp = b.win32_heaps.process(&mut b.win32_memory)?;
                let heap = b.win32_heaps.get(hp)?;
                let _ = b.win32_global.free(heap, lp);
            }
            Ok(1)
        }
        ("ReuseDDElParam", [lp, _in, out, lo, hi]) => {
            let (lp, out_m, lo, hi) = (word(*lp)?, word(*out)?, word(*lo)?, word(*hi)?);
            if matches!(out_m, 0x3e4 | 0x3e2 | 0x3e5 | 0x3e7) {
                if lp > 0xffff {
                    let b = state(vm).map_err(|_| 8u32)?;
                    let hp = b.win32_heaps.process(&mut b.win32_memory)?;
                    let heap = b.win32_heaps.get(hp)?;
                    let _ = b.win32_global.free(heap, lp);
                }
                return global_new(vm, &bytes_of(&[lo, hi]));
            }
            Ok((hi & 0xffff) << 16 | (lo & 0xffff))
        }
        ("ImpersonateDdeClientWindow", [_c, _s]) => Ok(1),
        _ => Err(INVALID_PARAMETER),
    }
}

/// DPI_AWARENESS_CONTEXT handles -1 .. -5.
fn dpi_context(c: u32) -> Option<u32> {
    matches!(c, 0xffff_fffb..=0xffff_ffff).then_some(c)
}

fn pointer_id(vm: &mut Vm, id: Value) -> R<()> {
    let on = state(vm).map_err(|_| 8u32)?.win32_ui.mouse_in_pointer == Some(true);
    if on && word(id)? == 1 { Ok(()) } else { Err(INVALID_PARAMETER) }
}
/// POINTER_INFO (96 bytes) for the mouse pointer.
fn pointer_info(vm: &mut Vm) -> R<Vec<u8>> {
    let pt = win::cursor_screen(vm)?;
    let down = win::keys(vm).map_err(|_| 1235u32)?;
    let user = u(vm)?;
    let hwnd = user.window_from_point(pt);
    let time = user.session.last_input;
    let flags = 0x4 | 0x2 | if down[1] { 0x10 | 0x20 } else { 0 } | if down[2] { 0x40 } else { 0 };
    let mut b = bytes_of(&[4, 1, 0, flags, 0, 0, hwnd, 0, 0]);
    b.extend(bytes_of(&[pt[0] as u32, pt[1] as u32, pt[0] as u32, pt[1] as u32, pt[0] as u32, pt[1] as u32, pt[0] as u32, pt[1] as u32]));
    b.extend(bytes_of(&[0, time, 0]));
    b.extend_from_slice(&0u64.to_le_bytes());
    b.extend(bytes_of(&[0]));
    b.resize(96, 0);
    Ok(b)
}

fn change_mode(vm: &mut Vm, mode: Option<DisplayMode>) -> R<()> {
    u(vm)?.session.display_mode = mode;
    let m = match mode {
        Some(m) => m,
        None => host_mode(vm)?,
    };
    let tops = u(vm)?.z_order(0);
    for h in tops {
        // WM_DISPLAYCHANGE
        let _ = u(vm)?.post(Msg { hwnd: h, message: 0x7e, wparam: m.bpp, lparam: m.height << 16 | (m.width & 0xffff), ..Default::default() });
    }
    Ok(())
}
