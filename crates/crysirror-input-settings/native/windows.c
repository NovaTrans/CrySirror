// SPDX-License-Identifier: MPL-2.0
#define UNICODE
#define _UNICODE
#include "settings.h"
// Windows base declarations must precede the common-control declarations.
// clang-format off
#include <windows.h>
#include <commctrl.h>
// clang-format on
static HWND window, devices, slots, actions, live, status, meters[8], labels[8];
static char *deviceText, *actionText;
static int capturing;
static wchar_t *wide(const char *s) {
  int n = MultiByteToWideChar(CP_UTF8, 0, s, -1, NULL, 0);
  wchar_t *w = calloc(n, sizeof(wchar_t));
  if (w)
    MultiByteToWideChar(CP_UTF8, 0, s, -1, w, n);
  return w;
}
static void settext(HWND w, const char *s) {
  wchar_t *t = wide(s);
  if (t) {
    SetWindowTextW(w, t);
    free(t);
  }
}
static const char *keyname(WPARAM k, LPARAM info) {
  const char *physical = (info & (1L << 24)) ? NULL : physical_key((info >> 16) & 255);
  if (physical)
    return physical;
  static char name[8];
  switch (k) {
  case VK_RETURN:
    return "enter";
  case VK_SPACE:
    return "space";
  case VK_LEFT:
    return "left";
  case VK_RIGHT:
    return "right";
  case VK_UP:
    return "up";
  case VK_DOWN:
    return "down";
  case VK_TAB:
    return "tab";
  case VK_ESCAPE:
    return "escape";
  case VK_BACK:
    return "backspace";
  case VK_HOME:
    return "home";
  case VK_END:
    return "end";
  case VK_PRIOR:
    return "page_up";
  case VK_NEXT:
    return "page_down";
  case VK_INSERT:
    return "insert";
  case VK_DELETE:
    return "delete";
  case VK_SHIFT:
    return "shift";
  case VK_CONTROL:
    return "ctrl";
  case VK_MENU:
    return "alt";
  default:
    if (k >= VK_F1 && k <= VK_F12) {
      snprintf(name, sizeof name, "f%d", (int)(k - VK_F1 + 1));
      return name;
    }
    return NULL;
  }
}
static LRESULT CALLBACK proc(HWND w, UINT msg, WPARAM wp, LPARAM lp) {
  switch (msg) {
  case WM_CLOSE:
    ShowWindow(w, SW_HIDE);
    command(7, 0);
    return 0;
  case WM_ACTIVATE:
    if (LOWORD(wp) == WA_INACTIVE) {
      command(3, 0);
      command(9, 0);
    }
    break;
  case WM_COMMAND: {
    int id = LOWORD(wp), notification = HIWORD(wp);
    if (id == 101 && notification == CBN_SELCHANGE)
      command(1, (int)SendMessage(devices, CB_GETCURSEL, 0, 0));
    else if (id == 108 && notification == CBN_SELCHANGE)
      command(8, (int)SendMessage(slots, CB_GETCURSEL, 0, 0));
    else if (id >= 2 && id <= 5)
      command(id, id == 2 ? (int)SendMessage(actions, CB_GETCURSEL, 0, 0) : 0);
    return 0;
  }
  }
  return DefWindowProcW(w, msg, wp, lp);
}
static HWND widget(const wchar_t *cls, const wchar_t *title, DWORD style, int x, int y, int width,
                   int height, int id) {
  HWND w = CreateWindowExW(0, cls, title, WS_CHILD | WS_VISIBLE | style, x, y, width, height,
                           window, (HMENU)(INT_PTR)id, GetModuleHandleW(NULL), NULL);
  SendMessage(w, WM_SETFONT, (WPARAM)GetStockObject(DEFAULT_GUI_FONT), TRUE);
  return w;
}
int cs_init(void) {
  if (window)
    return 1;
  INITCOMMONCONTROLSEX controls = {sizeof controls, ICC_PROGRESS_CLASS};
  InitCommonControlsEx(&controls);
  WNDCLASSW c = {0};
  c.lpfnWndProc = proc;
  c.hInstance = GetModuleHandleW(NULL);
  c.lpszClassName = L"CrySirrorInputSettings";
  c.hCursor = LoadCursor(NULL, IDC_ARROW);
  c.hbrBackground = (HBRUSH)(COLOR_BTNFACE + 1);
  if (!RegisterClassW(&c) && GetLastError() != ERROR_CLASS_ALREADY_EXISTS)
    return 0;
  window = CreateWindowExW(WS_EX_CONTROLPARENT, c.lpszClassName, L"CrySirror Settings — Input",
                           WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX, CW_USEDEFAULT,
                           CW_USEDEFAULT, 820, 740, NULL, NULL, c.hInstance, NULL);
  if (!window)
    return 0;
  widget(L"STATIC", L"Input device", 0, 20, 20, 110, 24, 0);
  devices =
      widget(L"COMBOBOX", L"", CBS_DROPDOWNLIST | WS_TABSTOP | WS_VSCROLL, 140, 16, 640, 300, 101);
  widget(L"STATIC", L"Profile slot", 0, 20, 58, 110, 24, 0);
  slots = widget(L"COMBOBOX", L"", CBS_DROPDOWNLIST | WS_TABSTOP, 140, 54, 260, 300, 108);
  for (int i = 0; i < 16; i++) {
    wchar_t b[32];
    swprintf(b, 32, L"Profile %d", i + 1);
    SendMessage(slots, CB_ADDSTRING, 0, (LPARAM)b);
  }
  SendMessage(slots, CB_SETCURSEL, 0, 0);
  widget(L"STATIC",
         L"Independent mappings; multiplayer player assignment is not supported. Identical "
         L"controllers may require profile selection after reconnecting.",
         0, 20, 96, 760, 48, 0);
  live = widget(L"STATIC", L"", 0, 20, 150, 760, 96, 0);
  for (int i = 0; i < 8; i++) {
    labels[i] = widget(L"STATIC", L"", 0, 20, 252 + i * 30, 230, 24, 0);
    meters[i] = widget(PROGRESS_CLASSW, L"", 0, 260, 252 + i * 30, 520, 22, 0);
    SendMessage(meters[i], PBM_SETRANGE32, 0, 2000);
  }
  widget(L"STATIC", L"Output control", 0, 20, 502, 110, 24, 0);
  actions =
      widget(L"COMBOBOX", L"", CBS_DROPDOWNLIST | WS_TABSTOP | WS_VSCROLL, 140, 498, 640, 360, 102);
  status = widget(L"STATIC", L"", 0, 20, 542, 760, 68, 0);
  widget(L"BUTTON", L"Rebind…", WS_TABSTOP, 20, 630, 150, 32, 2);
  widget(L"BUTTON", L"Cancel capture", WS_TABSTOP, 180, 630, 170, 32, 3);
  widget(L"BUTTON", L"Restore defaults", WS_TABSTOP, 360, 630, 180, 32, 4);
  widget(L"BUTTON", L"Swap conflict", WS_TABSTOP, 550, 630, 180, 32, 5);
  return 1;
}
void cs_show(void) {
  if (cs_init()) {
    ShowWindow(window, SW_SHOW);
    SetForegroundWindow(window);
  }
}
int cs_visible(void) { return window && IsWindowVisible(window); }
// Called from the winit message hook too: child controls normally consume keys.
int cs_message(const MSG *m) {
  if (!window || !(m->hwnd == window || IsChild(window, m->hwnd)))
    return 0;
  if (m->message == WM_KEYDOWN || m->message == WM_SYSKEYDOWN || m->message == WM_KEYUP ||
      m->message == WM_SYSKEYUP) {
    const char *n = keyname(m->wParam, m->lParam);
    int down = m->message == WM_KEYDOWN || m->message == WM_SYSKEYDOWN;
    if (n && (!down || !(m->lParam & (1L << 30))))
      key(n, down);
    if (capturing)
      return 1;
  }
  return IsDialogMessageW(window, (MSG *)m);
}
void cs_pump(void) {
  MSG m;
  for (int i = 0; i < 64 && PeekMessageW(&m, window, 0, 0, PM_REMOVE); i++) {
    if (!cs_message(&m)) {
      TranslateMessage(&m);
      DispatchMessageW(&m);
    }
  }
}
void cs_standalone_pump(void) { cs_pump(); }
static void choices(HWND w, const char *s, char **last) {
  if (!*last || strcmp(*last, s)) {
    int selected = (int)SendMessage(w, CB_GETCURSEL, 0, 0);
    SendMessage(w, CB_RESETCONTENT, 0, 0);
    char *copy = _strdup(s);
    char *p = copy;
    while (p) {
      char *next = strchr(p, '\n');
      if (next)
        *next++ = 0;
      wchar_t *t = wide(p);
      SendMessage(w, CB_ADDSTRING, 0, (LPARAM)t);
      free(t);
      p = next;
    }
    free(copy);
    SendMessage(w, CB_SETCURSEL, selected < 0 ? 0 : selected, 0);
    free(*last);
    *last = _strdup(s);
  }
}
void cs_update(const char *d, int selected, int slot, const char *a, const char *l, const char *s,
               const double *v, int capture) {
  if (!window)
    return;
  choices(devices, d, &deviceText);
  choices(actions, a, &actionText);
  SendMessage(devices, CB_SETCURSEL, selected, 0);
  SendMessage(slots, CB_SETCURSEL, slot, 0);
  EnableWindow(slots, selected != 0);
  settext(live, l);
  settext(status, s);
  for (int i = 0; i < 8; i++) {
    char b[80];
    snprintf(b, sizeof b, "%s  %+.2f", axes[i], v[i]);
    settext(labels[i], b);
    SendMessage(meters[i], PBM_SETPOS,
                (WPARAM)((i == 4 || i == 5) ? v[i] * 2000 : (v[i] + 1) * 1000), 0);
  }
  capturing = capture;
}
void cs_destroy(void) {
  if (window)
    DestroyWindow(window);
  window = NULL;
  free(deviceText);
  free(actionText);
  deviceText = actionText = NULL;
  qr = qw = 0;
}
