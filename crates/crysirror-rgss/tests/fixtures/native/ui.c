// SPDX-License-Identifier: MPL-2.0
// USER32 and DirectInput fixture for win32_ui_probe.rb: DDEML between two
// instances of this process, enumeration callbacks, WinEvent hooks, a
// modeless dialog with IsDialogMessage, and DirectInput 7/8 devices, data
// formats, buffered data and action maps. Each export returns 0 or the
// number of the failed step. COM is called through vtable slots.
typedef struct Obj { void **vt; } Obj;
typedef long(__stdcall *M0)(Obj *);
typedef long(__stdcall *M1)(Obj *, unsigned long);
typedef long(__stdcall *M2)(Obj *, unsigned long, unsigned long);
typedef long(__stdcall *M3)(Obj *, unsigned long, unsigned long, unsigned long);
typedef long(__stdcall *M4)(Obj *, unsigned long, unsigned long, unsigned long, unsigned long);
typedef long(__stdcall *M5)(Obj *, unsigned long, unsigned long, unsigned long, unsigned long, unsigned long);
#define U(p) ((unsigned long)(p))
#define C0(o, i) ((M0)(o)->vt[i])(o)
#define C1(o, i, a) ((M1)(o)->vt[i])(o, U(a))
#define C2(o, i, a, b) ((M2)(o)->vt[i])(o, U(a), U(b))
#define C3(o, i, a, b, c) ((M3)(o)->vt[i])(o, U(a), U(b), U(c))
#define C4(o, i, a, b, c, d) ((M4)(o)->vt[i])(o, U(a), U(b), U(c), U(d))
#define C5(o, i, a, b, c, d, e) ((M5)(o)->vt[i])(o, U(a), U(b), U(c), U(d), U(e))
#define CHECK(n, cond) do { if (!(cond)) return (n); } while (0)

typedef unsigned long DW;
typedef struct { DW d1; unsigned short d2, d3; unsigned char d4[8]; } GUID;
typedef DW(__stdcall *DdeCb)(DW, DW, DW, DW, DW, DW, DW, DW);

#define IMPORT __declspec(dllimport)
IMPORT DW __stdcall DdeInitializeA(DW *, DdeCb, DW, DW);
IMPORT int __stdcall DdeUninitialize(DW);
IMPORT DW __stdcall DdeCreateStringHandleA(DW, const char *, int);
IMPORT DW __stdcall DdeQueryStringA(DW, DW, char *, DW, int);
IMPORT int __stdcall DdeFreeStringHandle(DW, DW);
IMPORT DW __stdcall DdeNameService(DW, DW, DW, DW);
IMPORT DW __stdcall DdeConnect(DW, DW, DW, void *);
IMPORT int __stdcall DdeDisconnect(DW);
IMPORT DW __stdcall DdeClientTransaction(const void *, DW, DW, DW, DW, DW, DW, DW *);
IMPORT DW __stdcall DdeCreateDataHandle(DW, const void *, DW, DW, DW, DW, DW);
IMPORT DW __stdcall DdeGetData(DW, void *, DW, DW);
IMPORT int __stdcall DdeFreeDataHandle(DW);
IMPORT int __stdcall DdePostAdvise(DW, DW, DW);
IMPORT DW __stdcall DdeGetLastError(DW);
IMPORT int __stdcall SetPropA(DW, const char *, DW);
IMPORT int __stdcall EnumPropsExA(DW, void *, DW);
IMPORT int __stdcall EnumDisplayMonitors(DW, void *, void *, DW);
IMPORT int __stdcall GetSystemMetrics(int);
IMPORT DW __stdcall SetWinEventHook(DW, DW, DW, void *, DW, DW, DW);
IMPORT int __stdcall UnhookWinEvent(DW);
IMPORT void __stdcall NotifyWinEvent(DW, DW, long, long);
IMPORT DW __stdcall CreateDialogIndirectParamA(DW, const void *, DW, void *, DW);
IMPORT int __stdcall IsDialogMessageA(DW, const void *);
IMPORT int __stdcall DestroyWindow(DW);
IMPORT int __stdcall IsWindow(DW);
IMPORT long __stdcall GetWindowLongA(DW, int);
IMPORT long __stdcall SetWindowLongA(DW, int, long);
IMPORT DW __stdcall GetDlgItem(DW, int);
IMPORT long __stdcall DefDlgProcA(DW, DW, DW, long);
IMPORT DW __stdcall GetModuleHandleA(const char *);
IMPORT long __stdcall DirectInput8Create(DW, DW, const GUID *, Obj **, void *);
IMPORT long __stdcall DirectInputCreateEx(DW, DW, const GUID *, Obj **, void *);
IMPORT const void *__stdcall GetdfDIJoystick(void);
IMPORT long __stdcall CoCreateInstance(const GUID *, void *, DW, const GUID *, Obj **);
IMPORT long __stdcall DllGetClassObject(const GUID *, const GUID *, Obj **);

int _fltused;
int __stdcall DllEntry(void *h, DW reason, void *r) { (void)h; (void)reason; (void)r; return 1; }

static void zero(void *p, DW n) { for (DW i = 0; i < n; i++) ((unsigned char *)p)[i] = 0; }
static int same(const char *a, const char *b) { while (*a && *a == *b) a++, b++; return *a == *b; }

// ---- DDEML: a server and a client instance in this process
static DW srv, cli, hsvc, htopic, hitem;
static char poked[16], advised[16];
static int connects, confirms, executes, adv_starts;

static DW __stdcall server_cb(DW type, DW fmt, DW conv, DW hsz1, DW hsz2, DW data, DW d1, DW d2) {
  (void)conv; (void)d1; (void)d2;
  switch (type) {
  case 0x1062: connects++; return hsz1 == htopic && hsz2 == hsvc;          // XTYP_CONNECT
  case 0x8072: confirms++; return 0;                                         // XTYP_CONNECT_CONFIRM
  case 0x20b0:                                                               // XTYP_REQUEST
  case 0x2022:                                                               // XTYP_ADVREQ
    if (fmt != 1 || hsz2 != hitem) return 0;
    return type == 0x20b0 ? DdeCreateDataHandle(srv, "hello", 6, 0, hitem, 1, 0) : DdeCreateDataHandle(srv, "advise", 7, 0, hitem, 1, 0);
  case 0x4090:                                                               // XTYP_POKE
    DdeGetData(data, poked, sizeof poked, 0);
    return 0x8000;                                                           // DDE_FACK
  case 0x4050: executes++; return 0x8000;                                    // XTYP_EXECUTE
  case 0x1030: adv_starts++; return 1;                                       // XTYP_ADVSTART
  }
  return 0;
}
static DW __stdcall client_cb(DW type, DW fmt, DW conv, DW hsz1, DW hsz2, DW data, DW d1, DW d2) {
  (void)fmt; (void)conv; (void)hsz1; (void)hsz2; (void)d1; (void)d2;
  if (type == 0x4010) {                                                      // XTYP_ADVDATA
    DdeGetData(data, advised, sizeof advised, 0);
    return 0x8000;                                                           // DDE_FACK
  }
  return 0;
}

long __stdcall ui_dde(void) {
  CHECK(1, DdeInitializeA(&srv, server_cb, 0, 0) == 0);
  CHECK(2, DdeInitializeA(&cli, client_cb, 0x10, 0) == 0);                 // APPCMD_CLIENTONLY
  hsvc = DdeCreateStringHandleA(srv, "CrySvc", 1004);
  htopic = DdeCreateStringHandleA(srv, "Topic", 1004);
  hitem = DdeCreateStringHandleA(srv, "Item", 1004);
  CHECK(3, hsvc && htopic && hitem && DdeCreateStringHandleA(cli, "crysvc", 1004) == hsvc);
  char name[16];
  CHECK(4, DdeQueryStringA(cli, htopic, name, sizeof name, 1004) == 5 && same(name, "Topic"));
  // no server yet
  CHECK(5, DdeConnect(cli, hsvc, htopic, 0) == 0 && DdeGetLastError(cli) == 0x400a);
  CHECK(6, DdeNameService(srv, hsvc, 0, 1) != 0);                           // DNS_REGISTER
  DW conv = DdeConnect(cli, hsvc, htopic, 0);
  CHECK(7, conv && connects == 1 && confirms == 1);
  DW result = 0;
  DW data = DdeClientTransaction(0, 0, conv, hitem, 1, 0x20b0, 1000, &result);  // XTYP_REQUEST
  char got[16];
  CHECK(8, data && DdeGetData(data, got, sizeof got, 0) == 6 && same(got, "hello") && (result & 0x8000));
  DdeFreeDataHandle(data);
  CHECK(9, DdeClientTransaction("abc", 4, conv, hitem, 1, 0x4090, 1000, &result) == 1 && same(poked, "abc"));
  CHECK(10, DdeClientTransaction("[run]", 6, conv, 0, 0, 0x4050, 1000, &result) == 1 && executes == 1);
  CHECK(11, DdeClientTransaction(0, 0, conv, hitem, 1, 0x1030, 1000, &result) == 1 && adv_starts == 1);
  CHECK(12, DdePostAdvise(srv, htopic, hitem) && same(advised, "advise"));
  CHECK(13, DdeDisconnect(conv) && !DdeDisconnect(conv));
  CHECK(14, DdeFreeStringHandle(srv, hitem));
  CHECK(15, DdeUninitialize(cli) && DdeUninitialize(srv));
  return 0;
}

// ---- enumeration callbacks and WinEvents
static int props, monitors, events;
static int __stdcall prop_cb(DW h, const char *s, DW data, DW lp) {
  (void)h;
  if ((DW)s > 0xffff && same(s, "fixture") && data == 42 && lp == 7) props++;
  else if ((DW)s <= 0xffff) props += 100;
  return 1;
}
static int __stdcall monitor_cb(DW m, DW hdc, const long *r, DW lp) {
  (void)hdc;
  if (m && lp == 9 && r[2] - r[0] == GetSystemMetrics(0) && r[3] - r[1] == GetSystemMetrics(1)) monitors++;
  return 1;
}
static void __stdcall event_cb(DW hook, DW event, DW h, long obj, long child, DW thread, DW time) {
  (void)hook; (void)thread; (void)time;
  if (event == 0x8000 && h == 1 && obj == -4 && child == 0) events++;
}

long __stdcall ui_enum(void) {
  CHECK(1, SetPropA(1, "fixture", 42));
  CHECK(2, EnumPropsExA(1, prop_cb, 7) && props == 1);
  CHECK(3, EnumDisplayMonitors(0, 0, monitor_cb, 9) && monitors == 1);
  DW hook = SetWinEventHook(0x8000, 0x80ff, 0, event_cb, 0, 0, 0);
  CHECK(4, hook != 0);
  NotifyWinEvent(0x8000, 1, -4, 0);                                         // EVENT_OBJECT_CREATE, OBJID_CLIENT
  NotifyWinEvent(0x0003, 1, -4, 0);                                         // outside the hooked range
  CHECK(5, events == 1);
  CHECK(6, UnhookWinEvent(hook) && !UnhookWinEvent(hook));
  NotifyWinEvent(0x8000, 1, -4, 0);
  CHECK(7, events == 1);
  return 0;
}

// ---- a modeless dialog from an in-memory DLGTEMPLATE
static DW init_param, commands, dialog;
static long __stdcall dialog_proc(DW h, DW msg, DW wp, long lp) {
  if (msg == 0x110) { init_param = (DW)lp; dialog = h; return 1; }       // WM_INITDIALOG
  if (msg == 0x111) { commands = commands * 10 + (wp & 0xffff); return 1; } // WM_COMMAND
  return 0;
}

long __stdcall ui_dialog(void) {
  // DLGTEMPLATE: WS_POPUP|WS_VISIBLE|WS_CAPTION, one item; menu, class, title
  static unsigned short t[64];
  zero(t, sizeof t);
  DW *h = (DW *)t;
  h[0] = 0x90c00000, h[1] = 0;
  t[4] = 1;                                                                  // cdit
  t[5] = 10, t[6] = 10, t[7] = 120, t[8] = 60;                               // x, y, cx, cy
  int at = 9;
  t[at++] = 0, t[at++] = 0;                                                  // no menu, default class
  t[at++] = 'T', t[at++] = 0;                                                // title
  at = (at + 1) & ~1;                                                        // DWORD alignment
  DW *item = (DW *)&t[at];
  item[0] = 0x50010001, item[1] = 0;                                         // WS_CHILD|WS_VISIBLE|WS_TABSTOP|BS_DEFPUSHBUTTON
  at += 4;
  t[at++] = 5, t[at++] = 5, t[at++] = 40, t[at++] = 14, t[at++] = 1;        // x, y, cx, cy, id IDOK
  t[at++] = 0xffff, t[at++] = 0x80;                                          // Button
  t[at++] = 'O', t[at++] = 'K', t[at++] = 0;
  t[at++] = 0;                                                               // creation data
  DW dlg = CreateDialogIndirectParamA(0, t, 1, dialog_proc, 1234);
  CHECK(1, dlg && dialog == dlg && init_param == 1234);
  CHECK(2, (DW)GetWindowLongA(dlg, 4) == (DW)dialog_proc);                // DWLP_DLGPROC
  DW ok = GetDlgItem(dlg, 1);
  CHECK(3, ok != 0);
  DW msg[7] = {dlg, 0x100, 0x0d, 0, 0, 0, 0};                                // WM_KEYDOWN VK_RETURN
  CHECK(4, IsDialogMessageA(dlg, msg) && commands == 1);
  msg[2] = 0x1b;                                                             // VK_ESCAPE: IDCANCEL
  CHECK(5, IsDialogMessageA(dlg, msg) && commands == 12);
  DW other[7] = {1, 0x100, 0x0d, 0, 0, 0, 0};
  CHECK(6, !IsDialogMessageA(dlg, other));
  // DefDlgProc: the dialog procedure first, WM_CLOSE becomes IDCANCEL
  DefDlgProcA(dlg, 0x10, 0, 0);
  CHECK(7, commands == 122);
  CHECK(8, DestroyWindow(dlg) && !IsWindow(dlg));
  return 0;
}

// ---- DirectInput
static const GUID IID_DI8A = {0xBF798030, 0x483A, 0x4DA2, {0xAA, 0x99, 0x5D, 0x64, 0xED, 0x36, 0x97, 0x00}};
static const GUID IID_DI7A = {0x9A4CB684, 0x236D, 0x11D3, {0x8E, 0x9D, 0x00, 0xC0, 0x4F, 0x68, 0x44, 0xAE}};
static const GUID IID_DIDEV7A = {0x57D7C6BC, 0x2356, 0x11D3, {0x8E, 0x9D, 0x00, 0xC0, 0x4F, 0x68, 0x44, 0xAE}};
static const GUID CLSID_DI8 = {0x25E609E4, 0xB259, 0x11CF, {0xBF, 0xC7, 0x44, 0x45, 0x53, 0x54, 0x00, 0x00}};
static const GUID IID_CF = {1, 0, 0, {0xC0, 0, 0, 0, 0, 0, 0, 0x46}};
static const GUID GUID_SysKeyboard = {0x6F1D2B61, 0xD5A0, 0x11CF, {0xBF, 0xC7, 0x44, 0x45, 0x53, 0x54, 0x00, 0x00}};
static const GUID GUID_SysMouse = {0x6F1D2B60, 0xD5A0, 0x11CF, {0xBF, 0xC7, 0x44, 0x45, 0x53, 0x54, 0x00, 0x00}};
static const GUID GUID_Key = {0x55728220, 0xD33C, 0x11CF, {0xBF, 0xC7, 0x44, 0x45, 0x53, 0x54, 0x00, 0x00}};
static const GUID GUID_XAxis = {0xA36D02E0, 0xC9F3, 0x11CF, {0xBF, 0xC7, 0x44, 0x45, 0x53, 0x54, 0x00, 0x00}};
static const GUID GUID_YAxis = {0xA36D02E1, 0xC9F3, 0x11CF, {0xBF, 0xC7, 0x44, 0x45, 0x53, 0x54, 0x00, 0x00}};
static const GUID GUID_Unknown = {0x12345678, 0, 0, {1, 2, 3, 4, 5, 6, 7, 8}};

static int devices, keyboards, objects;
static int __stdcall device_cb(const DW *inst, DW ref) {
  if (inst[0] != 580 || ref != 5) return 0;
  devices++;
  const GUID *g = (const GUID *)(inst + 1);
  if (g->d1 == GUID_SysKeyboard.d1 && (inst[9] & 0xff) == 0x13) keyboards++;
  return 1;
}
static int __stdcall object_cb(const DW *o, DW ref) {
  (void)ref;
  if (o[0] == 316) objects++;
  return 1;
}

typedef struct { DW pguid, ofs, type, flags; } ObjFmt;

long __stdcall ui_dinput(void) {
  DW inst = GetModuleHandleA(0);
  Obj *di, *kb, *mouse, *x;
  CHECK(1, DirectInput8Create(inst, 0x0700, &IID_DI8A, &di, 0) == (long)0x8007047E);  // DIERR_OLDDIRECTINPUTVERSION
  CHECK(2, DirectInput8Create(inst, 0x0800, &IID_DI8A, &di, 0) == 0);
  CHECK(3, C4(di, 4, 0, device_cb, 5, 1) == 0 && devices >= 2 && keyboards == 1);  // EnumDevices(ALL, ATTACHEDONLY)
  CHECK(4, C3(di, 3, &GUID_Unknown, &x, 0) == (long)0x80040154 && x == 0);          // DIERR_DEVICENOTREG
  CHECK(5, C3(di, 3, &GUID_SysKeyboard, &kb, 0) == 0);
  // c_dfDIKeyboard: 256 optional keys
  static ObjFmt keys[256];
  for (int i = 0; i < 256; i++) keys[i].pguid = U(&GUID_Key), keys[i].ofs = i, keys[i].type = 0x8000000c | (i << 8), keys[i].flags = 0;
  DW df[6] = {24, 16, 2, 256, 256, U(keys)};
  unsigned char state[256];
  CHECK(6, C2(kb, 9, 256, state) == (long)0x8007000C);                                 // GetDeviceState before Acquire
  CHECK(7, C1(kb, 11, df) == 0);                                                       // SetDataFormat
  CHECK(8, C2(kb, 13, 1, 0xa) == 0);                                                   // SetCooperativeLevel(NONEXCLUSIVE|BACKGROUND)
  DW prop[5] = {20, 16, 0, 0, 16};
  CHECK(9, C2(kb, 6, 1, prop) == 0);                                                   // DIPROP_BUFFERSIZE
  CHECK(10, C2(kb, 9, 256, state) == (long)0x8007000C);                                // DIERR_NOTACQUIRED
  CHECK(11, C0(kb, 7) == 0);                                                           // Acquire
  CHECK(12, C2(kb, 9, 255, state) == (long)0x80070057);                                // wrong size
  CHECK(13, C2(kb, 9, 256, state) == 0);
  DW caps[11];
  zero(caps, sizeof caps);
  caps[0] = 44;
  CHECK(14, C1(kb, 3, caps) == 0 && (caps[1] & 1) && caps[4] > 90 && caps[2] == 0x413);  // GetCapabilities
  CHECK(15, C3(kb, 4, object_cb, 0, 0) == 0 && objects == (int)caps[4]);             // EnumObjects(ALL)
  DW info[79];
  zero(info, sizeof info);
  info[0] = 316;
  CHECK(16, C3(kb, 14, info, 0x1e, 1) == 0 && same((char *)&info[8], "A") && info[5] == 0x1e);  // GetObjectInfo(DIK_A, BYOFFSET)
  DW data[20];
  DW n = 20;
  CHECK(17, C4(kb, 10, 20, data, &n, 0) == 0 && n == 0);                               // GetDeviceData: no input
  // Action map: DIKEYBOARD_SPACE and an unmappable axis
  DW actions[20];
  zero(actions, sizeof actions);
  actions[0] = 77, actions[1] = 0x81000400 | 0x39;
  actions[10] = 78, actions[11] = 0xFF00C201;                                         // DIAXIS_ANY_X_1
  DW af[82];
  zero(af, sizeof af);
  af[0] = 328, af[1] = 40, af[2] = 8, af[3] = 2, af[4] = U(actions), af[9] = 0x01000000, af[10] = 8;
  CHECK(18, C3(kb, 29, af, 0, 0) == 0);                                                // BuildActionMap
  CHECK(19, actions[9] == 0x20 && (actions[8] & 0xffffff) == (0x04 | (0x39 << 8)) && actions[19] == 0);
  CHECK(20, C0(kb, 8) == 0 && C3(kb, 30, af, 0, 0) == 0);                              // Unacquire, SetActionMap
  CHECK(21, C0(kb, 7) == 0 && C2(kb, 9, 8, data) == 0);                                // action-mapped state
  CHECK(22, C0(kb, 2) == 0);                                                           // Release
  // Mouse with c_dfDIMouse
  CHECK(23, C3(di, 3, &GUID_SysMouse, &mouse, 0) == 0);
  ObjFmt mf[7] = {{U(&GUID_XAxis), 0, 0x00ffff03, 0}, {U(&GUID_YAxis), 4, 0x00ffff03, 0}, {0, 8, 0x80ffff03, 0},
                  {0, 12, 0x00ffff0c, 0}, {0, 13, 0x00ffff0c, 0}, {0, 14, 0x80ffff0c, 0}, {0, 15, 0x80ffff0c, 0}};
  DW mdf[6] = {24, 16, 2, 16, 7, U(mf)};
  CHECK(24, C1(mouse, 11, mdf) == 0 && C0(mouse, 7) == 0);
  long ms[4];
  CHECK(25, C2(mouse, 9, 16, ms) == 0 && ms[2] == 0);
  DW axismode[5] = {20, 16, 0, 0, 0};
  CHECK(26, C2(mouse, 5, 2, axismode) == 0 && axismode[4] == 1);                      // DIPROPAXISMODE_REL
  CHECK(27, C0(mouse, 2) == 0);
  // c_dfDIJoystick from dinput8.dll
  const DW *joy = GetdfDIJoystick();
  CHECK(28, joy && joy[0] == 24 && joy[3] == 80 && joy[4] == 44);
  CHECK(29, C0(di, 2) == 0);
  // DirectInput 7 through DirectInputCreateEx and a CreateDeviceEx device
  CHECK(30, DirectInputCreateEx(inst, 0x0800, &IID_DI7A, &di, 0) == (long)0x80070481);  // DIERR_BETADIRECTINPUTVERSION
  CHECK(31, DirectInputCreateEx(inst, 0x0700, &IID_DI7A, &di, 0) == 0);
  CHECK(32, C4(di, 9, &GUID_SysKeyboard, &IID_DIDEV7A, &kb, 0) == 0);                 // CreateDeviceEx
  DW info7[79];
  zero(info7, sizeof info7);
  info7[0] = 580;
  CHECK(33, C1(kb, 15, info7) == 0 && (info7[9] & 0xff) == 3);                         // GetDeviceInfo: DIDEVTYPE_KEYBOARD
  C0(kb, 2);
  C0(di, 2);
  // CoCreateInstance and the class factory
  CHECK(34, CoCreateInstance(&CLSID_DI8, 0, 1, &IID_DI8A, &di) == 0);
  CHECK(35, C2(di, 7, inst, 0x0800) == 0);                                             // Initialize
  C0(di, 2);
  Obj *cf;
  CHECK(36, DllGetClassObject(&CLSID_DI8, &IID_CF, &cf) == 0);
  CHECK(37, C3(cf, 3, 0, &IID_DI8A, &di) == 0 && C0(di, 2) == 0 && C0(cf, 2) == 0);
  return 0;
}
