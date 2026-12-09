# SPDX-License-Identifier: MPL-2.0
# USER32 beyond windows and messages, GDI regions and DirectInput through
# Win32API and native/ui.dll; ui_replay.py checks the shaped and layered
# popups in the captured frame.
def api(dll, name, args)
  Win32API.new(dll, name, args, "l")
end
def u(name, args)
  api("user32", name, args)
end
def g(name, args)
  api("gdi32", name, args)
end
def check(label, cond)
  raise "#{label} failed (#{api("kernel32", "GetLastError", "").call})" unless cond
end
last_error = api("kernel32", "GetLastError", "")
bg = Sprite.new
bg.bitmap = Bitmap.new(Graphics.width, Graphics.height)
bg.bitmap.fill_rect(0, 0, Graphics.width, Graphics.height, Color.new(10, 200, 30))
Graphics.update

# ---- rectangles and characters
a = [0, 0, 10, 10].pack("l4")
b = [5, 5, 20, 8].pack("l4")
out = "\0" * 16
check("UnionRect", u("UnionRect", "ppp").call(out, a, b) == 1 && out.unpack("l4") == [0, 0, 20, 10])
check("SubtractRect", u("SubtractRect", "ppp").call(out, a, [0, 0, 10, 4].pack("l4")) == 1 && out.unpack("l4") == [0, 4, 10, 10])
check("OffsetRect", u("OffsetRect", "pll").call(a, 3, -2) == 1 && a.unpack("l4") == [3, -2, 13, 8])
check("EqualRect", u("EqualRect", "pp").call(a, a.dup) == 1)
s = "abc\0"
u("CharUpperA", "p").call(s)
check("CharUpperA", s == "ABC\0")
check("IsCharAlphaA", u("IsCharAlphaA", "l").call(0x61) == 1 && u("IsCharAlphaA", "l").call(0x31) == 0)
check("IsCharUpperW", u("IsCharUpperW", "l").call(0x41) == 1)
sb = "aBc"
check("CharLowerBuffA", u("CharLowerBuffA", "pl").call(sb, 2) == 2 && sb == "abc")
# ---- keyboard
check("VkKeyScanA", u("VkKeyScanA", "l").call(0x41) == 0x141 && u("VkKeyScanA", "l").call(0x61) == 0x41)
ks = "\0" * 256
ks[0x10] = "\x80"
ch = "\0\0"
check("ToAscii", u("ToAscii", "llppl").call(0x41, 0x1e, ks, ch, 0) == 1 && ch[0, 1] == "A")
name = "\0" * 9
check("GetKeyboardLayoutNameA", u("GetKeyboardLayoutNameA", "p").call(name) == 1 && name == "00000411\0")
check("GetKBCodePage", u("GetKBCodePage", "").call == 932)
check("RegisterHotKey", u("RegisterHotKey", "llll").call(1, 7, 2, 0x4b) == 1)
check("RegisterHotKey twice", u("RegisterHotKey", "llll").call(1, 8, 2, 0x4b) == 0 && last_error.call == 1409)
check("UnregisterHotKey", u("UnregisterHotKey", "ll").call(1, 7) == 1 && u("UnregisterHotKey", "ll").call(1, 7) == 0)
# ---- properties and class information
check("SetPropA", u("SetPropA", "lpl").call(1, "probe", 5) == 1 && u("GetPropA", "lp").call(1, "PROBE") == 5)
check("RemovePropA", u("RemovePropA", "lp").call(1, "probe") == 5 && u("GetPropA", "lp").call(1, "probe") == 0)
wc = [48].pack("L") + "\0" * 44
atom = u("GetClassInfoExA", "lpp").call(0, "Button", wc)
check("GetClassInfoExA", atom != 0 && wc.unpack("L12")[0] == 48 && wc.unpack("L12")[2] != 0)
# ---- child windows: scroll bars, caret, controls
pt = [0, 0].pack("l2")
u("ClientToScreen", "lp").call(1, pt)
ox, oy = pt.unpack("l2")
create = u("CreateWindowExA", "lpplllllllll")
host = create.call(0, "Static", "host", 0x40200000, 300, 10, 100, 100, 1, 900, 0, 0) # WS_CHILD|WS_VSCROLL
check("CreateWindowExA", host != 0)
si = [28, 7, 0, 100, 10, 95, 0].pack("L7")
check("SetScrollInfo", u("SetScrollInfo", "llpl").call(host, 1, si, 1) == 91)
check("GetScrollPos", u("GetScrollPos", "ll").call(host, 1) == 91)
q = [28, 0x17, 0, 0, 0, 0, 0].pack("L7")
check("GetScrollInfo", u("GetScrollInfo", "llp").call(host, 1, q) == 1 && q.unpack("l7")[2, 4] == [0, 100, 10, 91])
sbi = [60].pack("L") + "\0" * 56
check("GetScrollBarInfo", u("GetScrollBarInfo", "llp").call(host, -5, sbi) == 1)
check("CreateCaret", u("CreateCaret", "llll").call(host, 0, 2, 16) == 1)
check("SetCaretPos", u("SetCaretPos", "ll").call(5, 6) == 1)
cp = "\0" * 8
check("GetCaretPos", u("GetCaretPos", "p").call(cp) == 1 && cp.unpack("l2") == [5, 6])
check("ShowCaret", u("ShowCaret", "l").call(host) == 1 && u("ShowCaret", "l").call(host) == 0)
check("DestroyCaret", u("DestroyCaret", "").call == 1 && u("DestroyCaret", "").call == 0)
send = u("SendMessageA", "llll")
sendp = u("SendMessageA", "llpp")
sendlp = u("SendMessageA", "lllp")
edit = create.call(0, "Edit", "hello world", 0x40000004, 0, 0, 80, 40, host, 901, 0, 0) # ES_MULTILINE
check("EM_SETSEL", send.call(edit, 0xb1, 0, 5) == 1)
check("EM_REPLACESEL", sendlp.call(edit, 0xc2, 1, "bye") == 0)
buf = "\0" * 32
check("WM_GETTEXT", sendlp.call(edit, 0x0d, 32, buf) == 9 && buf[0, 9] == "bye world")
check("EM_CANUNDO", send.call(edit, 0xc6, 0, 0) == 1 && send.call(edit, 0xc7, 0, 0) == 1)
check("EM_UNDO", u("GetWindowTextA", "lpl").call(edit, buf, 32) == 11 && buf[0, 11] == "hello world")
sendlp.call(edit, 0x0c, 0, "one\r\ntwo\r\nthree")
check("EM_GETLINECOUNT", send.call(edit, 0xba, 0, 0) == 3 && send.call(edit, 0xbb, 2, 0) == 10)
check("EM_LINELENGTH", send.call(edit, 0xc1, 5, 0) == 3)
line = [16].pack("S") + "\0" * 14
check("EM_GETLINE", sendlp.call(edit, 0xc4, 2, line) == 5 && line[0, 5] == "three")
list = create.call(0, "ListBox", "", 0x40000002, 0, 50, 80, 40, host, 902, 0, 0) # LBS_SORT
%w[pear apple fig].each { |w| sendlp.call(list, 0x180, 0, w) }
check("LB_GETCOUNT", send.call(list, 0x18b, 0, 0) == 3)
check("LB_FINDSTRINGEXACT", sendlp.call(list, 0x1a2, -1, "fig") == 1)
check("LB_SETCURSEL", send.call(list, 0x186, 2, 0) == 2 && send.call(list, 0x188, 0, 0) == 2)
check("LB_GETTEXT", sendlp.call(list, 0x189, 0, buf) == 5 && buf[0, 5] == "apple")
check("LB_DELETESTRING", send.call(list, 0x182, 0, 0) == 2)
combo = create.call(0, "ComboBox", "", 0x40000003, 0, 0, 80, 100, host, 903, 0, 0)
%w[low high].each { |w| sendlp.call(combo, 0x143, 0, w) }
check("CB_SETCURSEL", send.call(combo, 0x14e, 1, 0) == 1 && u("GetWindowTextA", "lpl").call(combo, buf, 32) == 4 && buf[0, 4] == "high")
box = create.call(0, "Button", "x", 0x40000003, 0, 0, 20, 20, host, 904, 0, 0) # BS_AUTOCHECKBOX
send.call(box, 0xf5, 0, 0)
check("BM_CLICK", send.call(box, 0xf0, 0, 0) == 1)
bar = create.call(0, "ScrollBar", "", 0x40000000, 0, 0, 80, 16, host, 905, 0, 0)
send.call(bar, 0xe2, 0, 50)
check("SBM_SETPOS", send.call(bar, 0xe0, 80, 0) == 0 && send.call(bar, 0xe1, 0, 0) == 50)
# ---- MDI
client = create.call(0, "MDIClient", "", 0x40000000, 0, 0, 100, 100, host, 906, 0, 0)
static_atom = u("GetClassInfoExA", "lpp").call(0, "Static", [48].pack("L") + "\0" * 44)
mcs = [static_atom, 0, 0, 0x80000000, 0x80000000, 0x80000000, 0x80000000, 0, 0].pack("L9")
child = sendlp.call(client, 0x220, 0, mcs)
check("WM_MDICREATE", child != 0 && send.call(client, 0x229, 0, 0) == child)
# ---- menus
menu = u("CreatePopupMenu", "").call
u("AppendMenuA", "lllp").call(menu, 0, 10, "&Open")
u("AppendMenuA", "lllp").call(menu, 0, 11, "&Save")
u("AppendMenuA", "lllp").call(menu, 0, 12, "E&xit")
check("InsertMenuA by position", api("user32", "InsertMenuA", "lllll").call(menu, 1, 0x400 | 0x800, 0, 0) == 1)
check("GetMenuItemCount", u("GetMenuItemCount", "l").call(menu) == 4)
check("GetMenuStringA", u("GetMenuStringA", "llpll").call(menu, 11, buf, 32, 0) == 5 && buf[0, 5] == "&Save")
check("ModifyMenuA", api("user32", "ModifyMenuA", "llllp").call(menu, 11, 0, 13, "Save &As") == 1)
check("CheckMenuRadioItem", u("CheckMenuRadioItem", "lllll").call(menu, 0, 3, 2, 0x400) == 1)
check("GetMenuState", u("GetMenuState", "lll").call(menu, 2, 0x400) & 0x208 == 0x208)
check("SetMenuDefaultItem", u("SetMenuDefaultItem", "lll").call(menu, 13, 0) == 1 && u("GetMenuDefaultItem", "lll").call(menu, 0, 0) == 13)
text_mem = api("kernel32", "GlobalAlloc", "ll").call(0x40, 32)
mii = [48, 0x1d3, 0, 0, 0, 0, 0, 0, 0, text_mem, 32, 0].pack("L12")
check("GetMenuItemInfoA", u("GetMenuItemInfoA", "lllp").call(menu, 2, 1, mii) == 1)
f = mii.unpack("L12")
txt = "\0" * 32
api("kernel32", "RtlMoveMemory", "plp").call(txt, text_mem, 32)
check("MENUITEMINFO", f[4] == 13 && f[3] & 0x1000 != 0 && f[10] == 8 && txt[0, 8] == "Save &As")
check("RemoveMenu", u("RemoveMenu", "lll").call(menu, 1, 0x400) == 1 && u("GetMenuItemCount", "l").call(menu) == 3)
check("IsMenu", u("IsMenu", "l").call(menu) == 1 && u("DestroyMenu", "l").call(menu) == 1 && u("IsMenu", "l").call(menu) == 0)
# ---- clipboard
galloc = api("kernel32", "GlobalAlloc", "ll")
glock = api("kernel32", "GlobalLock", "l")
gunlock = api("kernel32", "GlobalUnlock", "l")
move = api("kernel32", "RtlMoveMemory", "plp")
movep = api("kernel32", "RtlMoveMemory", "lpl")
seq = u("GetClipboardSequenceNumber", "").call
check("OpenClipboard", u("OpenClipboard", "l").call(1) == 1 && u("OpenClipboard", "l").call(1) == 0)
check("EmptyClipboard", u("EmptyClipboard", "").call == 1)
wtext = "テスト".unpack("U*").pack("v*") + "\0\0"
hg = galloc.call(2, wtext.size)
movep.call(glock.call(hg), wtext, wtext.size)
gunlock.call(hg)
check("SetClipboardData", u("SetClipboardData", "ll").call(13, hg) == hg && u("CloseClipboard", "").call == 1)
check("GetClipboardSequenceNumber", u("GetClipboardSequenceNumber", "").call == seq + 1)
check("IsClipboardFormatAvailable", u("IsClipboardFormatAvailable", "l").call(1) == 1 && u("CountClipboardFormats", "").call >= 3)
check("GetClipboardData closed", u("GetClipboardData", "l").call(1) == 0)
u("OpenClipboard", "l").call(1)
ha = u("GetClipboardData", "l").call(1)
ansi = "\0" * 8
move.call(ansi, glock.call(ha), 7)
gunlock.call(ha)
check("CF_TEXT synthesized", ansi[0, 7] == "\x83e\x83X\x83g\0")
u("CloseClipboard", "").call
fmt = u("RegisterClipboardFormatA", "p").call("CrySirror Probe")
check("GetClipboardFormatNameA", fmt >= 0xc000 && u("GetClipboardFormatNameA", "lpl").call(fmt, buf, 32) == 15 && buf[0, 15] == "CrySirror Probe")
# ---- GDI regions and clipping
r1 = g("CreateRectRgn", "llll").call(0, 0, 10, 10)
r2 = g("CreateRectRgn", "llll").call(5, 5, 15, 15)
rr = g("CreateRectRgn", "llll").call(0, 0, 0, 0)
check("CombineRgn", g("CombineRgn", "llll").call(rr, r1, r2, 2) == 3)
box4 = "\0" * 16
check("GetRgnBox", g("GetRgnBox", "lp").call(rr, box4) == 3 && box4.unpack("l4") == [0, 0, 15, 15])
check("PtInRegion", g("PtInRegion", "lll").call(rr, 12, 2) == 0 && g("PtInRegion", "lll").call(rr, 12, 12) == 1)
check("GetRegionData", g("GetRegionData", "llp").call(rr, 0, nil) == 80)
check("EqualRgn", g("EqualRgn", "ll").call(rr, r1) == 0 && g("CombineRgn", "llll").call(rr, r1, 0, 5) == 2 && g("EqualRgn", "ll").call(rr, r1) == 1)
tri = g("CreatePolygonRgn", "pll").call([0, 0, 20, 0, 0, 20].pack("l6"), 3, 1)
check("CreatePolygonRgn", g("PtInRegion", "lll").call(tri, 2, 2) == 1 && g("PtInRegion", "lll").call(tri, 18, 18) == 0)
mdc = g("CreateCompatibleDC", "l").call(0)
bmp = g("CreateCompatibleBitmap", "lll").call(u("GetDC", "l").call(0), 20, 20)
g("SelectObject", "ll").call(mdc, bmp)
ell = g("CreateEllipticRgn", "llll").call(0, 0, 20, 20)
check("SelectClipRgn", g("SelectClipRgn", "ll").call(mdc, ell) == 3)
red = g("CreateSolidBrush", "l").call(0x0000ff)
u("FillRect", "lpl").call(mdc, [0, 0, 20, 20].pack("l4"), red)
check("clipped FillRect", g("GetPixel", "lll").call(mdc, 10, 10) == 0x0000ff && g("GetPixel", "lll").call(mdc, 0, 0) != 0x0000ff)
clipbox = "\0" * 16
check("GetClipBox", g("GetClipBox", "lp").call(mdc, clipbox) == 3 && clipbox.unpack("l4") == [0, 0, 20, 20])
# ---- shaped and layered popups over the game window (checked in the frame)
brush = ->(c) { g("CreateSolidBrush", "l").call(c) }
paint = lambda do |h, color, rect|
  dc = u("GetDC", "l").call(h)
  u("FillRect", "lpl").call(dc, rect.pack("l4"), brush.(color))
  u("ReleaseDC", "ll").call(h, dc)
end
shaped = create.call(0, "Static", "", 0x90000000, ox + 20, oy + 250, 60, 60, 1, 0, 0, 0)
paint.(shaped, 0x0000ff, [0, 0, 60, 60])
rgn = g("CreateEllipticRgn", "llll").call(0, 0, 60, 60)
check("SetWindowRgn", u("SetWindowRgn", "lll").call(shaped, rgn, 1) == 1 && g("GetObjectType", "l").call(rgn) == 0)
check("GetWindowRgnBox", u("GetWindowRgnBox", "lp").call(shaped, box4) == 3 && box4.unpack("l4") == [0, 0, 60, 60])
check("WindowFromPoint outside the region", u("WindowFromPoint", "ll").call(ox + 21, oy + 251) != shaped)
check("WindowFromPoint inside the region", u("WindowFromPoint", "ll").call(ox + 50, oy + 280) == shaped)
alpha = create.call(0x80000, "Static", "", 0x90000000, ox + 100, oy + 250, 40, 40, 1, 0, 0, 0)
paint.(alpha, 0xff0000, [0, 0, 40, 40])
check("SetLayeredWindowAttributes", u("SetLayeredWindowAttributes", "llll").call(alpha, 0, 128, 2) == 1)
kv = "\0" * 4
ka = "\0"
kf = "\0" * 4
check("GetLayeredWindowAttributes", u("GetLayeredWindowAttributes", "lppp").call(alpha, kv, ka, kf) == 1 && ka.unpack("C")[0] == 128 && kf.unpack("L")[0] == 2)
keyed = create.call(0x80000, "Static", "", 0x90000000, ox + 160, oy + 250, 40, 40, 1, 0, 0, 0)
paint.(keyed, 0xff00ff, [0, 0, 40, 40])
paint.(keyed, 0x00ffff, [10, 10, 30, 30])
u("SetLayeredWindowAttributes", "llll").call(keyed, 0xff00ff, 0, 1)
hidden = create.call(0x80000, "Static", "", 0x90000000, ox + 280, oy + 250, 40, 40, 1, 0, 0, 0)
paint.(hidden, 0xffffff, [0, 0, 40, 40])
# UpdateLayeredWindow from a 32-bit DIB with premultiplied alpha
ulw = create.call(0x80000, "Static", "", 0x90000000, ox + 220, oy + 250, 40, 40, 1, 0, 0, 0)
bmi = [40, 40, -40, 1, 32, 0, 0, 0, 0, 0, 0].pack("LllSSL6")
bits = "\0" * 4
dib = g("CreateDIBSection", "lplpll").call(0, bmi, 0, bits, 0, 0)
movep.call(bits.unpack("L")[0], ([0, 0, 128, 128].pack("C4") * 1600), 6400)
sdc = g("CreateCompatibleDC", "l").call(0)
g("SelectObject", "ll").call(sdc, dib)
check("UpdateLayeredWindow", u("UpdateLayeredWindow", "llppplppl").call(ulw, 0, nil, [40, 40].pack("l2"), sdc, [0, 0].pack("l2"), 0, [0, 0, 255, 1].pack("C4"), 2) == 1)
# ---- display settings, monitors and DPI
dm = "\0" * 156
dm[36, 2] = [156].pack("S")
check("EnumDisplaySettingsA", u("EnumDisplaySettingsA", "plp").call(nil, -1, dm) == 1)
width = u("GetSystemMetrics", "l").call(0)
check("current mode", dm[108, 8].unpack("L2") == [width, u("GetSystemMetrics", "l").call(1)] && dm[104, 4].unpack("L")[0] == 32)
mode = dm.dup
mode[40, 4] = [0x1c0000].pack("L")
mode[104, 12] = [32, 640, 480].pack("L3")
check("ChangeDisplaySettingsA", u("ChangeDisplaySettingsA", "pl").call(mode, 0) == 0 && u("GetSystemMetrics", "l").call(0) == 640)
mode[104, 12] = [32, 641, 480].pack("L3")
check("bad mode", u("ChangeDisplaySettingsA", "pl").call(mode, 2) == -2)
check("restore mode", u("ChangeDisplaySettingsA", "pl").call(nil, 0) == 0 && u("GetSystemMetrics", "l").call(0) == width)
dd = [424].pack("L") + "\0" * 420
check("EnumDisplayDevicesA", u("EnumDisplayDevicesA", "plpl").call(nil, 0, dd, 0) == 1 && dd[4, 12] == "\\\\.\\DISPLAY1")
check("EnumDisplayDevicesA end", u("EnumDisplayDevicesA", "plpl").call(nil, 1, dd, 0) == 0)
check("GetDpiForSystem", u("GetDpiForSystem", "").call == 96 && u("GetDpiForWindow", "l").call(1) == 96)
check("DPI contexts", u("IsValidDpiAwarenessContext", "l").call(-6) == 0 && u("SetProcessDpiAwarenessContext", "l").call(-4) == 1)
check("GetAwarenessFromDpiAwarenessContext", u("GetAwarenessFromDpiAwarenessContext", "l").call(-2) == 1)
# ---- window stations and desktops
desk = u("GetThreadDesktop", "l").call(api("kernel32", "GetCurrentThreadId", "").call)
check("OpenInputDesktop", desk != 0 && u("OpenInputDesktop", "lll").call(0, 0, 0) == desk)
other = u("CreateDesktopA", "pplllp").call("Other", nil, nil, 0, 0, nil)
check("CreateDesktopA", other != 0 && u("SwitchDesktop", "l").call(other) == 0 && last_error.call == 5)
check("CloseDesktop", u("CloseDesktop", "l").call(other) == 1)
# ---- deferred positioning, raw input, session queries
dwp = u("BeginDeferWindowPos", "l").call(1)
dwp = u("DeferWindowPos", "llllllll").call(dwp, host, 0, 310, 20, 90, 90, 4)
check("EndDeferWindowPos", u("EndDeferWindowPos", "l").call(dwp) == 1)
wr = "\0" * 16
u("GetWindowRect", "lp").call(host, wr)
check("deferred move", wr.unpack("l4")[2] - wr.unpack("l4")[0] == 90)
check("RegisterRawInputDevices", u("RegisterRawInputDevices", "pll").call([1, 6, 0, 1].pack("SSLL"), 1, 12) == 1)
n = [0].pack("L")
check("GetRawInputDeviceList", u("GetRawInputDeviceList", "ppl").call(nil, n, 8) == 0 && n.unpack("L")[0] == 2)
n = [4].pack("L")
check("GetRegisteredRawInputDevices", u("GetRegisteredRawInputDevices", "ppl").call("\0" * 48, n, 12) == 1)
check("GetGuiResources", u("GetGuiResources", "ll").call(-1, 0) > 0)
check("MessageBeep", u("MessageBeep", "l").call(0) == 1)
check("SetDoubleClickTime", u("SetDoubleClickTime", "l").call(300) == 1 && u("GetDoubleClickTime", "").call == 300)
check("LockWorkStation", u("LockWorkStation", "").call == 0 && last_error.call == 50)
check("privileged", u("RegisterLogonProcess", "ll").call(0, 0) == 0 && last_error.call == 5)
check("ExitWindowsEx", u("ExitWindowsEx", "ll").call(1, 0) == 0 && last_error.call == 1314)
# ---- guest-code callbacks and DirectInput (native/ui.dll)
%w[ui_dde ui_enum ui_dialog ui_dinput].each do |fn|
  r = Win32API.new("ui.dll", fn, "", "l").call
  raise "#{fn} step #{r}" unless r == 0
end
loop do
  Graphics.update
  File.open("win32-result.txt", "wb") { |f| f.write("passed") } if Graphics.frame_count == 5
end
