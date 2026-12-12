// SPDX-License-Identifier: MPL-2.0
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
// Main-thread-only widget boundary. Widgets enqueue bounded commands; Rust
// owns capture, validation, device state and persistence. No VM callbacks.
static struct {
  int kind, value;
} queue[128];
static unsigned qr, qw;
static void command(int kind, int value) {
  if (qw - qr < 128) {
    queue[qw % 128].kind = kind;
    queue[qw % 128].value = value;
    qw++;
  }
}
int cs_poll(int *kind, int *value) {
  if (qr == qw)
    return 0;
  *kind = queue[qr % 128].kind;
  *value = queue[qr % 128].value;
  qr++;
  return 1;
}
static const char *keynames[] = {"enter",
                                 "space",
                                 "left",
                                 "right",
                                 "up",
                                 "down",
                                 "tab",
                                 "w",
                                 "a",
                                 "s",
                                 "d",
                                 "shift",
                                 "ctrl",
                                 "e",
                                 "q",
                                 "f",
                                 "mouse_left",
                                 "mouse_right",
                                 "r",
                                 "escape",
                                 "backspace",
                                 "home",
                                 "end",
                                 "page_up",
                                 "page_down",
                                 "0",
                                 "1",
                                 "2",
                                 "3",
                                 "4",
                                 "5",
                                 "6",
                                 "7",
                                 "8",
                                 "9",
                                 "f1",
                                 "f2",
                                 "f3",
                                 "f4",
                                 "f5",
                                 "f6",
                                 "f7",
                                 "f8",
                                 "f9",
                                 "f10",
                                 "f11",
                                 "f12",
                                 "insert",
                                 "wheel_up",
                                 "wheel_down",
                                 "c",
                                 "l",
                                 "mouse_middle",
                                 "z",
                                 "alt",
                                 "delete",
                                 "h",
                                 "i",
                                 "j",
                                 "m",
                                 "v",
                                 "t",
                                 "b",
                                 "n"};
static void key(const char *name, int down) {
  for (int i = 0; i < 64; i++)
    if (!strcmp(name, keynames[i])) {
      command(6, (down ? 1 : -1) * (i + 1));
      break;
    }
}
static const char *axes[] = {"Left stick X", "Left stick Y",  "Right stick X", "Right stick Y",
                             "Left trigger", "Right trigger", "D-pad X",       "D-pad Y"};

// Canonical physical positions, matching winit: PC set-1 non-extended
// scan codes / Linux evdev key codes. Text layout must not change bindings.
static inline const char *physical_key(unsigned code) {
  switch (code) {
  case 1:
    return "escape";
  case 2:
    return "1";
  case 3:
    return "2";
  case 4:
    return "3";
  case 5:
    return "4";
  case 6:
    return "5";
  case 7:
    return "6";
  case 8:
    return "7";
  case 9:
    return "8";
  case 10:
    return "9";
  case 11:
    return "0";
  case 14:
    return "backspace";
  case 15:
    return "tab";
  case 16:
    return "q";
  case 17:
    return "w";
  case 18:
    return "e";
  case 19:
    return "r";
  case 20:
    return "t";
  case 23:
    return "i";
  case 28:
    return "enter";
  case 29:
    return "ctrl";
  case 30:
    return "a";
  case 31:
    return "s";
  case 32:
    return "d";
  case 33:
    return "f";
  case 35:
    return "h";
  case 36:
    return "j";
  case 38:
    return "l";
  case 42:
    return "shift";
  case 44:
    return "z";
  case 46:
    return "c";
  case 47:
    return "v";
  case 48:
    return "b";
  case 49:
    return "n";
  case 50:
    return "m";
  case 54:
    return "shift";
  case 56:
    return "alt";
  case 57:
    return "space";
  case 59:
    return "f1";
  case 60:
    return "f2";
  case 61:
    return "f3";
  case 62:
    return "f4";
  case 63:
    return "f5";
  case 64:
    return "f6";
  case 65:
    return "f7";
  case 66:
    return "f8";
  case 67:
    return "f9";
  case 68:
    return "f10";
  case 71:
    return "7";
  case 72:
    return "8";
  case 73:
    return "9";
  case 75:
    return "4";
  case 76:
    return "5";
  case 77:
    return "6";
  case 79:
    return "1";
  case 80:
    return "2";
  case 81:
    return "3";
  case 82:
    return "0";
  case 87:
    return "f11";
  case 88:
    return "f12";
  case 96:
    return "enter";
  case 97:
    return "ctrl";
  case 100:
    return "alt";
  case 102:
    return "home";
  case 103:
    return "up";
  case 104:
    return "page_up";
  case 105:
    return "left";
  case 106:
    return "right";
  case 107:
    return "end";
  case 108:
    return "down";
  case 109:
    return "page_down";
  case 110:
    return "insert";
  case 111:
    return "delete";
  default:
    return NULL;
  }
}
