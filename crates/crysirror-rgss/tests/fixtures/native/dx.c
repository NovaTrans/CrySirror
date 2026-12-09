// SPDX-License-Identifier: MPL-2.0
// DirectDraw/DirectSound fixture for win32_dx_probe.rb: windowed primary
// writes (colorfill Blt, Lock/Unlock), an exclusive full-screen flip loop
// that never returns, and a streaming sound buffer written ahead of its
// play cursor. COM is called through vtable slots (no SDK headers).
typedef struct Obj { void **vt; } Obj;
typedef long(__stdcall *M0)(Obj *);
typedef long(__stdcall *M1)(Obj *, unsigned long);
typedef long(__stdcall *M2)(Obj *, unsigned long, unsigned long);
typedef long(__stdcall *M3)(Obj *, unsigned long, unsigned long, unsigned long);
typedef long(__stdcall *M4)(Obj *, unsigned long, unsigned long, unsigned long, unsigned long);
typedef long(__stdcall *M5)(Obj *, unsigned long, unsigned long, unsigned long, unsigned long, unsigned long);
typedef long(__stdcall *M7)(Obj *, unsigned long, unsigned long, unsigned long, unsigned long, unsigned long, unsigned long,
                            unsigned long);
#define U(p) ((unsigned long)(p))
#define C0(o, i) ((M0)(o)->vt[i])(o)
#define C1(o, i, a) ((M1)(o)->vt[i])(o, U(a))
#define C2(o, i, a, b) ((M2)(o)->vt[i])(o, U(a), U(b))
#define C3(o, i, a, b, c) ((M3)(o)->vt[i])(o, U(a), U(b), U(c))
#define C4(o, i, a, b, c, d) ((M4)(o)->vt[i])(o, U(a), U(b), U(c), U(d))
#define C5(o, i, a, b, c, d, e) ((M5)(o)->vt[i])(o, U(a), U(b), U(c), U(d), U(e))
#define C7(o, i, a, b, c, d, e, f, g) ((M7)(o)->vt[i])(o, U(a), U(b), U(c), U(d), U(e), U(f), U(g))

__declspec(dllimport) long __stdcall DirectDrawCreate(void *, Obj **, void *);
__declspec(dllimport) long __stdcall DirectSoundCreate(void *, Obj **, void *);
__declspec(dllimport) void __stdcall Sleep(unsigned long);
__declspec(dllimport) long __stdcall DirectSoundCreate8(void *, Obj **, void *);
__declspec(dllimport) long __stdcall DirectSoundCaptureCreate8(void *, Obj **, void *);
__declspec(dllimport) void *__stdcall CreateEventA(void *, int, int, const char *);
__declspec(dllimport) unsigned long __stdcall WaitForSingleObject(void *, unsigned long);

// The MSVC ABI marks floating-point use with this symbol (normally the CRT's).
int _fltused;

int __stdcall DllEntry(void *h, unsigned long reason, void *r) { (void)h; (void)reason; (void)r; return 1; }

static void zero(void *p, unsigned long n) { for (unsigned long i = 0; i < n; i++) ((unsigned char *)p)[i] = 0; }

static Obj *dd, *primary;

// Windowed (DDSCL_NORMAL): the primary surface is the desktop.
long __stdcall dd_window_fill(long sx, long sy, long w, long h, unsigned long fill, unsigned long locked) {
  long hr;
  if (!dd) {
    if ((hr = DirectDrawCreate(0, &dd, 0))) return hr;
    if ((hr = C2(dd, 20, 1, 8))) return hr;  // SetCooperativeLevel(MAIN, DDSCL_NORMAL)
    unsigned long desc[27];
    zero(desc, sizeof desc);
    desc[0] = 108, desc[1] = 1, desc[26] = 0x200;  // DDSD_CAPS, DDSCAPS_PRIMARYSURFACE
    if ((hr = C3(dd, 6, desc, &primary, 0))) return hr;
  }
  long rect[4] = {sx, sy, sx + w, sy + h};
  unsigned long fx[25];
  zero(fx, sizeof fx);
  fx[0] = 100, fx[20] = fill;  // DDBLTFX.dwFillColor
  if ((hr = C5(primary, 5, rect, 0, 0, 0x1000400, fx))) return hr;  // Blt DDBLT_COLORFILL|DDBLT_WAIT
  unsigned long desc[27];
  zero(desc, sizeof desc);
  desc[0] = 108;
  if ((hr = C4(primary, 25, 0, desc, 1, 0))) return hr;  // Lock(whole, DDLOCK_WAIT)
  long pitch = (long)desc[4];
  unsigned char *bits = (unsigned char *)desc[9];
  if (desc[21] != 32) return -2;  // ddpfPixelFormat.dwRGBBitCount
  for (long y = sy + h; y < sy + 2 * h; y++)
    for (long x = sx; x < sx + w; x++) *(unsigned long *)(bits + y * pitch + x * 4) = locked;
  return C1(primary, 32, 0);  // Unlock
}

// Exclusive full screen: 320x240x32 with one back buffer, flipped `frames`
// times (never returning when frames < 0).
long __stdcall dd_flip_loop(long frames, unsigned long color) {
  long hr;
  Obj *draw, *front, *back;
  if ((hr = DirectDrawCreate(0, &draw, 0))) return hr;
  if ((hr = C2(draw, 20, 1, 0x11))) return hr;  // DDSCL_FULLSCREEN|DDSCL_EXCLUSIVE
  if ((hr = C3(draw, 21, 320, 240, 32))) return hr;
  unsigned long desc[27];
  zero(desc, sizeof desc);
  desc[0] = 108, desc[1] = 0x21, desc[5] = 1, desc[26] = 0x200 | 0x10 | 0x8;  // PRIMARY|FLIP|COMPLEX
  if ((hr = C3(draw, 6, desc, &front, 0))) return hr;
  unsigned long caps = 4;  // DDSCAPS_BACKBUFFER
  if ((hr = C2(front, 12, &caps, &back))) return hr;
  unsigned long fx[25];
  zero(fx, sizeof fx);
  fx[0] = 100;
  for (long i = 0; frames < 0 || i < frames; i++) {
    fx[20] = color + (unsigned long)(i & 1);  // alternate the low bit each flip
    if ((hr = C5(back, 5, 0, 0, 0, 0x1000400, fx))) return hr;
    if ((hr = C2(front, 11, 0, 1))) return hr;  // Flip(DDFLIP_WAIT)
  }
  return 0;
}

static Obj *overlay;

// A 64x32 YUY2 overlay (BT.601 red) shown on the windowed primary at
// (sx, sy) with a destination color key: only where the primary shows the
// key color. The key is repainted on the left half every call, as a player
// does in WM_PAINT. Returns 0 on success.
long __stdcall dd_overlay(long sx, long sy, unsigned long key) {
  long hr;
  if (!primary) return -4;
  if (!overlay) {
    unsigned long desc[27];
    zero(desc, sizeof desc);
    desc[0] = 108, desc[1] = 1 | 2 | 4 | 0x1000, desc[2] = 32, desc[3] = 64;  // CAPS|HEIGHT|WIDTH|PIXELFORMAT
    desc[18] = 32, desc[19] = 4, desc[20] = 0x32595559, desc[21] = 16;     // DDPF_FOURCC 'YUY2'
    desc[26] = 0x80;                                                     // DDSCAPS_OVERLAY
    if ((hr = C3(dd, 6, desc, &overlay, 0))) return hr;
    zero(desc, sizeof desc);
    desc[0] = 108;
    if ((hr = C4(overlay, 25, 0, desc, 1, 0))) return hr;
    unsigned char *bits = (unsigned char *)desc[9];
    for (long y = 0; y < 32; y++)
      for (long x = 0; x < 64; x += 2) {
        unsigned char *p = bits + y * (long)desc[4] + x * 2;
        p[0] = 81, p[1] = 90, p[2] = 81, p[3] = 240;
      }
    if ((hr = C1(overlay, 32, 0))) return hr;
    unsigned long ck[2] = {key, key};
    if ((hr = C2(primary, 29, 4, ck))) return hr;  // DDCKEY_DESTOVERLAY
    long dest[4] = {sx, sy, sx + 64, sy + 32};
    if ((hr = C5(overlay, 33, 0, primary, dest, 0x4000 | 0x400, 0))) return hr;  // SHOW|KEYDEST
  }
  long left[4] = {sx, sy, sx + 32, sy + 32};
  unsigned long fx[25];
  zero(fx, sizeof fx);
  fx[0] = 100, fx[20] = key;
  return C5(primary, 5, left, 0, 0, 0x1000400, fx);
}

// Exclusive 320x240x8: fill with palette index 1, then change entry 1 and
// wait for vertical blanks forever (palette animation shows the new color).
long __stdcall dd_palette_loop(unsigned long first, unsigned long second) {
  long hr;
  Obj *draw, *front, *pal;
  if ((hr = DirectDrawCreate(0, &draw, 0))) return hr;
  if ((hr = C2(draw, 20, 1, 0x11))) return hr;
  if ((hr = C3(draw, 21, 320, 240, 8))) return hr;
  unsigned long entries[256];
  zero(entries, sizeof entries);
  entries[1] = first;
  if ((hr = C4(draw, 5, 0x44, entries, &pal, 0))) return hr;  // DDPCAPS_8BIT|ALLOW256
  unsigned long desc[27];
  zero(desc, sizeof desc);
  desc[0] = 108, desc[1] = 1, desc[26] = 0x200;
  if ((hr = C3(draw, 6, desc, &front, 0))) return hr;
  if ((hr = C1(front, 31, pal))) return hr;  // SetPalette
  unsigned long fx[25];
  zero(fx, sizeof fx);
  fx[0] = 100, fx[20] = 1;
  if ((hr = C5(front, 5, 0, 0, 0, 0x1000400, fx))) return hr;
  if ((hr = C4(pal, 6, 0, 1, 1, &second))) return hr;  // SetEntries(index 1)
  for (;;)
    if ((hr = C2(draw, 22, 1, 0))) return hr;  // WaitForVerticalBlank(DDWAITVB_BLOCKBEGIN)
}

static Obj *ds, *buffer;

// A looping 44.1 kHz 16-bit stereo buffer, written 50 ms at a time at the
// write cursor while it plays. Returns 0 when the play cursor moved.
long __stdcall ds_stream(long rounds) {
  long hr;
  if (!ds) {
    if ((hr = DirectSoundCreate(0, &ds, 0))) return hr;
    if ((hr = C2(ds, 6, 1, 2))) return hr;  // DSSCL_PRIORITY
    unsigned short fmt[9] = {1, 2, 44100 & 0xffff, 44100 >> 16, (44100 * 4) & 0xffff, (44100 * 4) >> 16, 4, 16, 0};
    unsigned long desc[5] = {20, 0, 44100 * 4, 0, U(fmt)};
    if ((hr = C3(ds, 3, desc, &buffer, 0))) return hr;
    void *p1, *p2;
    unsigned long n1, n2;
    if ((hr = C7(buffer, 11, 0, 0, &p1, &n1, &p2, &n2, 2))) return hr;  // DSBLOCK_ENTIREBUFFER
    zero(p1, n1);
    C4(buffer, 19, p1, n1, p2, n2);
    if ((hr = C3(buffer, 12, 0, 0, 1))) return hr;  // Play(DSBPLAY_LOOPING)
  }
  unsigned long first = 0, play = 0, write = 0;
  for (long r = 0; r < rounds; r++) {
    if ((hr = C2(buffer, 4, &play, &write))) return hr;
    if (r == 0) first = play;
    short *p1, *p2;
    unsigned long n1, n2;
    if ((hr = C7(buffer, 11, write, 44100 / 20 * 4, &p1, &n1, &p2, &n2, 0))) return hr;
    for (unsigned long i = 0; i < n1 / 2; i++) p1[i] = (i / 100) & 1 ? 8000 : -8000;
    for (unsigned long i = 0; p2 && i < n2 / 2; i++) p2[i] = (i / 100) & 1 ? 8000 : -8000;
    C4(buffer, 19, p1, n1, p2, n2);
    Sleep(20);
  }
  return play != first ? 0 : -3;
}

static const unsigned char IID_3DBuffer[16] = {0x86, 0xfa, 0x9a, 0x27, 0x81, 0x49, 0xce, 0x11, 0xa5, 0x21, 0x00, 0x20, 0xaf, 0x0b, 0xe5, 0x60};
static const unsigned char IID_3DListener[16] = {0x84, 0xfa, 0x9a, 0x27, 0x81, 0x49, 0xce, 0x11, 0xa5, 0x21, 0x00, 0x20, 0xaf, 0x0b, 0xe5, 0x60};
static const unsigned char IID_Notify[16] = {0x83, 0x07, 0x21, 0xb0, 0xcd, 0x89, 0xd0, 0x11, 0xaf, 0x08, 0x00, 0xa0, 0xc9, 0x25, 0xcd, 0x16};

static unsigned long fbits(float f) { union { float f; unsigned long u; } v; v.f = f; return v.u; }

// DirectSound 8 with 3D: a listener on the primary buffer and a mono 3D
// buffer to the listener's right, with a notification at its middle.
// Returns 0 when the middle notification fired while playing, otherwise a
// failing HRESULT or a negative step number.
long __stdcall ds_3d(void) {
  long hr;
  Obj *dev, *prim, *listener, *buf, *b3d, *notify;
  if ((hr = DirectSoundCreate8(0, &dev, 0))) return hr;
  if ((hr = C2(dev, 6, 1, 2))) return hr;
  unsigned long pdesc[9] = {36, 1 | 0x10, 0, 0, 0, 0, 0, 0, 0};  // PRIMARYBUFFER|CTRL3D
  if ((hr = C3(dev, 3, pdesc, &prim, 0))) return hr;
  if ((hr = C2(prim, 0, IID_3DListener, &listener))) return hr;
  if ((hr = C4(listener, 14, fbits(0), fbits(0), fbits(0), 0))) return hr;  // SetPosition(0,0,0, IMMEDIATE)
  unsigned short fmt[9] = {1, 1, 22050, 0, 44100 & 0xffff, 0, 2, 16, 0};
  // CTRL3D|CTRLVOLUME|CTRLFREQUENCY|CTRLPOSITIONNOTIFY, 1 s
  unsigned long desc[9] = {36, 0x10 | 0x80 | 0x20 | 0x100, 44100, 0, U(fmt), 0, 0, 0, 0};
  if ((hr = C3(dev, 3, desc, &buf, 0))) return hr;
  if (C1(buf, 16, 0) != (long)0x8878001e) return -1;  // SetPan without CTRLPAN
  void *p1, *p2;
  unsigned long n1, n2;
  if ((hr = C7(buf, 11, 0, 0, &p1, &n1, &p2, &n2, 2))) return hr;
  for (unsigned long i = 0; i < n1 / 2; i++) ((short *)p1)[i] = (i / 25) & 1 ? 9000 : -9000;
  C4(buf, 19, p1, n1, p2, n2);
  if ((hr = C2(buf, 0, IID_3DBuffer, &b3d))) return hr;
  if ((hr = C4(b3d, 19, fbits(4), fbits(0), fbits(0), 0))) return hr;  // SetPosition(4,0,0)
  float min = 0;
  if ((hr = C1(b3d, 8, &min))) return hr;  // GetMinDistance
  if (min != 1.0f) return -2;
  if ((hr = C2(buf, 0, IID_Notify, &notify))) return hr;
  void *half = CreateEventA(0, 0, 0, 0), *stop = CreateEventA(0, 0, 0, 0);
  unsigned long pos[4] = {22050, U(half), 0xffffffff, U(stop)};
  if ((hr = C2(notify, 3, 2, pos))) return hr;
  if ((hr = C3(buf, 12, 0, 0, 1))) return hr;  // Play(LOOPING)
  if (C2(notify, 3, 2, pos) != (long)0x88780032) return -3;  // not while playing
  if (WaitForSingleObject(half, 3000) != 0) return -4;
  if ((hr = C0(buf, 18))) return hr;  // Stop
  if (WaitForSingleObject(stop, 0) != 0) return -5;
  return 0;
}

// Capture 1 s of 22.05 kHz mono 16-bit from the granted input; wait for
// the notification at 0.25 s and return the peak sample of that part, or
// a failing HRESULT (DSERR_NODRIVER without an input).
long __stdcall ds_capture(void) {
  long hr;
  Obj *cap, *cb, *notify;
  if ((hr = DirectSoundCaptureCreate8(0, &cap, 0))) return hr;
  unsigned short fmt[9] = {1, 1, 22050, 0, 44100 & 0xffff, 0, 2, 16, 0};
  unsigned long desc[7] = {20, 0, 44100, 0, U(fmt), 0, 0};
  if ((hr = C3(cap, 3, desc, &cb, 0))) return hr;
  if ((hr = C2(cb, 0, IID_Notify, &notify))) return hr;
  void *quarter = CreateEventA(0, 0, 0, 0);
  unsigned long pos[2] = {11024, U(quarter)};
  if ((hr = C2(notify, 3, 1, pos))) return hr;
  if ((hr = C1(cb, 9, 1))) return hr;  // Start(LOOPING)
  if (WaitForSingleObject(quarter, 5000) != 0) return -6;
  short *p1, *p2;
  unsigned long n1, n2;
  if ((hr = C7(cb, 8, 0, 11024, &p1, &n1, &p2, &n2, 0))) return hr;
  long peak = 0;
  for (unsigned long i = 0; i < n1 / 2; i++) {
    long v = p1[i] < 0 ? -p1[i] : p1[i];
    if (v > peak) peak = v;
  }
  C4(cb, 11, p1, n1, p2, n2);
  C0(cb, 10);  // Stop
  return peak;
}
