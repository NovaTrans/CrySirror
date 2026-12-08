# SPDX-License-Identifier: MPL-2.0
# DirectDraw/GDI presentation and streaming DirectSound through dx.dll
# (native/dx.c). DX_MODE is replaced by dx_replay.py.
mode = "DX_MODE"
capture = Win32API.new("dx.dll", "ds_capture", "", "l")
bg = Sprite.new
bg.bitmap = Bitmap.new(Graphics.width, Graphics.height)
bg.bitmap.fill_rect(0, 0, Graphics.width, Graphics.height, Color.new(10, 200, 30))
if mode == "fullscreen"
  Graphics.update
  File.open("win32-result.txt", "wb") { |f| f.write("passed") }
  # Never returns: only frames presented by Flip reach the host.
  Win32API.new("dx.dll", "dd_flip_loop", "ll", "l").call(-1, 0x00ff00fe)
  raise "flip loop returned"
end
if mode == "palette"
  # no audio input granted for this run: no capture device
  r = capture.call
  raise "capture without a grant: #{r}" unless r == -2005401480 # DSERR_NODRIVER
  Graphics.update
  File.open("win32-result.txt", "wb") { |f| f.write("passed") }
  # 8-bit exclusive primary filled with index 1 (blue), then entry 1 set to
  # orange: the display follows the palette.
  Win32API.new("dx.dll", "dd_palette_loop", "ll", "l").call(0x00ff0000, 0x000080ff)
  raise "palette loop returned"
end
fill = Win32API.new("dx.dll", "dd_window_fill", "llllll", "l")
stream = Win32API.new("dx.dll", "ds_stream", "l", "l")
overlay = Win32API.new("dx.dll", "dd_overlay", "lll", "l")
getdc = Win32API.new("user32", "GetDC", "l", "l")
reldc = Win32API.new("user32", "ReleaseDC", "ll", "l")
fillrect = Win32API.new("user32", "FillRect", "lpl", "l")
brush = Win32API.new("gdi32", "CreateSolidBrush", "l", "l").call(0x0000ffff)
pt = [0, 0].pack("l2")
Win32API.new("user32", "ClientToScreen", "lp", "l").call(1, pt)
ox, oy = pt.unpack("l2")
# DirectSound 8: 3D buffer, control flags and position notifications.
r = Win32API.new("dx.dll", "ds_3d", "", "l").call
raise "ds_3d #{r}" unless r == 0
# Capture from the granted input (a 440 Hz sine at half scale).
r = capture.call
raise "ds_capture peak #{r}" unless r > 12000 && r < 20000
# Window z-order: popup A above the game window (filled once, persists and
# covers the game window's own DC drawing); popup B sent to the bottom
# (hidden behind the game window).
api = ->(name, args) { Win32API.new("user32", name, args, "l") }
create = api.("CreateWindowExA", "lpplllllllll")
popup_a = create.call(0, "Static", "", 0x90000000, ox + 140, oy + 30, 40, 30, 1, 0, 0, 0)
popup_b = create.call(0, "Static", "", 0x90000000, ox + 200, oy + 100, 40, 40, 1, 0, 0, 0)
raise "CreateWindowExA" if popup_a == 0 || popup_b == 0
raise "SetWindowPos" unless api.("SetWindowPos", "lllllll").call(popup_b, 1, 0, 0, 0, 0, 0x13) == 1
magenta = Win32API.new("gdi32", "CreateSolidBrush", "l", "l").call(0x00ff00ff)
cyan = Win32API.new("gdi32", "CreateSolidBrush", "l", "l").call(0x00ffff00)
[[popup_a, magenta], [popup_b, cyan]].each do |h, br|
  dc = getdc.call(h)
  fillrect.call(dc, [0, 0, 40, 40].pack("l4"), br)
  reldc.call(h, dc)
end
top = api.("GetTopWindow", "l").call(0)
above = api.("GetWindow", "ll").call(1, 3)
below = api.("GetWindow", "ll").call(1, 2)
hit_a = api.("WindowFromPoint", "ll").call(ox + 150, oy + 40)
hit_b = api.("WindowFromPoint", "ll").call(ox + 220, oy + 120)
order = [top == popup_a, above == popup_a, below == popup_b, hit_a == popup_a, hit_b == 1]
raise "z-order #{order.inspect}" unless order.all?
streamed = false
loop do
  Graphics.update
  # The same pixels every frame: each RGSS frame covered them again.
  r = fill.call(ox + 16, oy + 16, 64, 32, 0xff0000, 0x0000ff)
  raise "dd_window_fill #{r}" unless r == 0
  r = overlay.call(ox + 200, oy + 200, 0x00ff00ff)
  raise "dd_overlay #{r}" unless r == 0
  hdc = getdc.call(1)
  fillrect.call(hdc, [100, 16, 164, 48].pack("l4"), brush)
  reldc.call(1, hdc)
  next if streamed || Graphics.frame_count < 5
  r = stream.call(10)
  raise "ds_stream #{r}" unless r == 0
  streamed = true
  File.open("win32-result.txt", "wb") { |f| f.write("passed") }
end
