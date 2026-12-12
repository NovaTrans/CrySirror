// SPDX-License-Identifier: MPL-2.0
#include "settings.h"
#import <AppKit/AppKit.h>
static NSWindow *window;
static NSPopUpButton *devices, *slots, *actions;
static NSTextField *live, *status, *axisLabels[8];
static NSLevelIndicator *meters[8];
static NSString *deviceText, *actionText;
static id keyMonitor;
static BOOL capturing;
@interface CSSettings : NSObject <NSWindowDelegate>
@end
static CSSettings *owner;
@implementation CSSettings
- (void)showSettings:(id)sender {
  [window makeKeyAndOrderFront:nil];
}
- (void)quitSettings:(id)sender {
  [window orderOut:nil];
  command(7, 0);
}
- (void)selectDevice:(id)sender {
  command(1, (int)devices.indexOfSelectedItem);
}
- (void)selectSlot:(id)sender {
  command(8, (int)slots.indexOfSelectedItem);
}
- (void)rebind:(id)sender {
  command(2, (int)actions.indexOfSelectedItem);
}
- (void)cancel:(id)sender {
  command(3, 0);
}
- (void)defaults:(id)sender {
  command(4, 0);
}
- (void)swap:(id)sender {
  command(5, 0);
}
- (BOOL)windowShouldClose:(NSWindow *)sender {
  [sender orderOut:nil];
  command(7, 0);
  return NO;
}
- (void)windowDidResignKey:(NSNotification *)note {
  command(3, 0);
  command(9, 0);
}
@end
static NSTextField *label(NSString *text, NSRect rect) {
  NSTextField *v = [NSTextField wrappingLabelWithString:text];
  v.frame = rect;
  [window.contentView addSubview:v];
  return v;
}
static void button(NSString *title, SEL action, CGFloat x, CGFloat width) {
  NSButton *b = [NSButton buttonWithTitle:title target:owner action:action];
  b.frame = NSMakeRect(x, 18, width, 32);
  [window.contentView addSubview:b];
}
static const char *keyName(NSEvent *e) {
  switch (e.keyCode) {
  case 0:
    return "a";
  case 1:
    return "s";
  case 2:
    return "d";
  case 3:
    return "f";
  case 4:
    return "h";
  case 6:
    return "z";
  case 8:
    return "c";
  case 9:
    return "v";
  case 11:
    return "b";
  case 12:
    return "q";
  case 13:
    return "w";
  case 14:
    return "e";
  case 15:
    return "r";
  case 17:
    return "t";
  case 18:
    return "1";
  case 19:
    return "2";
  case 20:
    return "3";
  case 21:
    return "4";
  case 22:
    return "6";
  case 23:
    return "5";
  case 25:
    return "9";
  case 26:
    return "7";
  case 28:
    return "8";
  case 29:
    return "0";
  case 34:
    return "i";
  case 37:
    return "l";
  case 38:
    return "j";
  case 45:
    return "n";
  case 46:
    return "m";
  case 114:
    return "insert";
  case 76:
  case 36:
    return "enter";
  case 82:
    return "0";
  case 83:
    return "1";
  case 84:
    return "2";
  case 85:
    return "3";
  case 86:
    return "4";
  case 87:
    return "5";
  case 88:
    return "6";
  case 89:
    return "7";
  case 91:
    return "8";
  case 92:
    return "9";
  case 49:
    return "space";
  case 123:
    return "left";
  case 124:
    return "right";
  case 126:
    return "up";
  case 125:
    return "down";
  case 48:
    return "tab";
  case 53:
    return "escape";
  case 51:
    return "backspace";
  case 115:
    return "home";
  case 119:
    return "end";
  case 116:
    return "page_up";
  case 121:
    return "page_down";
  case 117:
    return "delete";
  case 122:
    return "f1";
  case 120:
    return "f2";
  case 99:
    return "f3";
  case 118:
    return "f4";
  case 96:
    return "f5";
  case 97:
    return "f6";
  case 98:
    return "f7";
  case 100:
    return "f8";
  case 101:
    return "f9";
  case 109:
    return "f10";
  case 103:
    return "f11";
  case 111:
    return "f12";
  default:
    return NULL;
  }
}
int cs_init(void) {
  if (![NSThread isMainThread])
    return 0;
  if (window)
    return 1;
  [NSApplication sharedApplication];
  owner = [CSSettings new];
  if (!NSApp.mainMenu) {
    [NSApp setActivationPolicy:NSApplicationActivationPolicyRegular];
    NSMenu *bar = [NSMenu new];
    NSMenuItem *root = [[NSMenuItem alloc] initWithTitle:@"CrySirror" action:nil keyEquivalent:@""];
    NSMenu *app = [[NSMenu alloc] initWithTitle:@"CrySirror"];
    NSMenuItem *settings = [[NSMenuItem alloc] initWithTitle:@"Settings…"
                                                      action:@selector(showSettings:)
                                               keyEquivalent:@","];
    settings.target = owner;
    [app addItem:settings];
    [app addItem:[NSMenuItem separatorItem]];
    NSMenuItem *quit = [[NSMenuItem alloc] initWithTitle:@"Quit CrySirror"
                                                  action:@selector(quitSettings:)
                                           keyEquivalent:@"q"];
    quit.target = owner;
    [app addItem:quit];
    root.submenu = app;
    [bar addItem:root];
    NSApp.mainMenu = bar;
  }
  window =
      [[NSWindow alloc] initWithContentRect:NSMakeRect(0, 0, 760, 660)
                                  styleMask:NSWindowStyleMaskTitled | NSWindowStyleMaskClosable |
                                            NSWindowStyleMaskMiniaturizable
                                    backing:NSBackingStoreBuffered
                                      defer:NO];
  window.title = @"CrySirror Settings — Input";
  window.releasedWhenClosed = NO;
  window.delegate = owner;
  [window center];
  label(@"Input device", NSMakeRect(24, 618, 110, 24));
  devices = [[NSPopUpButton alloc] initWithFrame:NSMakeRect(140, 614, 590, 30) pullsDown:NO];
  devices.target = owner;
  devices.action = @selector(selectDevice:);
  [devices setAccessibilityLabel:@"Input device"];
  [window.contentView addSubview:devices];
  label(@"Profile slot", NSMakeRect(24, 576, 110, 24));
  slots = [[NSPopUpButton alloc] initWithFrame:NSMakeRect(140, 572, 210, 30) pullsDown:NO];
  for (int i = 0; i < 16; i++)
    [slots addItemWithTitle:[NSString stringWithFormat:@"Profile %d", i + 1]];
  slots.target = owner;
  slots.action = @selector(selectSlot:);
  [slots setAccessibilityLabel:@"Controller profile slot"];
  [window.contentView addSubview:slots];
  label(@"Independent mappings; multiplayer player assignment is not supported. Identical "
        @"controllers may require profile selection after reconnecting.",
        NSMakeRect(24, 514, 706, 50));
  live = label(@"", NSMakeRect(24, 420, 706, 88));
  [live setAccessibilityLabel:@"Live buttons and keyboard"];
  live.font = [NSFont monospacedSystemFontOfSize:12 weight:NSFontWeightRegular];
  for (int i = 0; i < 8; i++) {
    CGFloat y = 390 - i * 30;
    axisLabels[i] = label(@(axes[i]), NSMakeRect(24, y, 220, 24));
    meters[i] = [[NSLevelIndicator alloc] initWithFrame:NSMakeRect(254, y, 476, 20)];
    meters[i].levelIndicatorStyle = NSLevelIndicatorStyleContinuousCapacity;
    meters[i].minValue = 0;
    meters[i].maxValue = (i == 4 || i == 5) ? 1 : 2;
    [meters[i] setAccessibilityLabel:@(axes[i])];
    [window.contentView addSubview:meters[i]];
  }
  label(@"Output control", NSMakeRect(24, 132, 110, 24));
  actions = [[NSPopUpButton alloc] initWithFrame:NSMakeRect(140, 128, 590, 30) pullsDown:NO];
  [actions setAccessibilityLabel:@"Output control and current binding"];
  [window.contentView addSubview:actions];
  status = label(@"", NSMakeRect(24, 56, 706, 66));
  button(@"Rebind…", @selector(rebind:), 24, 120);
  button(@"Cancel capture", @selector(cancel:), 154, 150);
  button(@"Swap conflict", @selector(swap:), 314, 150);
  button(@"Restore defaults", @selector(defaults:), 474, 180);
  keyMonitor = [NSEvent
      addLocalMonitorForEventsMatchingMask:NSEventMaskKeyDown | NSEventMaskKeyUp |
                                           NSEventMaskFlagsChanged
                                   handler:^NSEvent *(NSEvent *e) {
                                     if (e.window != window)
                                       return e;
                                     if (e.type == NSEventTypeFlagsChanged) {
                                       key("shift",
                                           (e.modifierFlags & NSEventModifierFlagShift) != 0);
                                       key("ctrl",
                                           (e.modifierFlags & NSEventModifierFlagControl) != 0);
                                       key("alt",
                                           (e.modifierFlags & NSEventModifierFlagOption) != 0);
                                     } else if (!e.isARepeat) {
                                       const char *n = keyName(e);
                                       if (n)
                                         key(n, e.type == NSEventTypeKeyDown);
                                     }
                                     return capturing ? nil : e;
                                   }];
  return 1;
}
void cs_show(void) {
  if (cs_init()) {
    [window makeKeyAndOrderFront:nil];
    [NSApp activateIgnoringOtherApps:YES];
  }
}
int cs_visible(void) { return window.visible; }
void cs_pump(void) { /* winit/SwiftUI owns the NSApplication event loop. */ }
void cs_standalone_pump(void) {
  NSEvent *e;
  while ((e = [NSApp nextEventMatchingMask:NSEventMaskAny
                                 untilDate:[NSDate distantPast]
                                    inMode:NSDefaultRunLoopMode
                                   dequeue:YES]))
    [NSApp sendEvent:e];
  [NSApp updateWindows];
}
static void choices(NSPopUpButton *p, NSString *text, NSString *__strong *last) {
  if (![*last isEqualToString:text]) {
    NSInteger selected = p.indexOfSelectedItem;
    [p removeAllItems];
    [p addItemsWithTitles:[text componentsSeparatedByString:@"\n"]];
    [p selectItemAtIndex:MAX(0, MIN(selected, p.numberOfItems - 1))];
    *last = text;
  }
}
void cs_update(const char *d, int selected, int slot, const char *a, const char *l, const char *s,
               const double *v, int capture) {
  if (!window)
    return;
  choices(devices, @(d), &deviceText);
  [devices selectItemAtIndex:selected];
  [slots selectItemAtIndex:slot];
  slots.enabled = selected != 0;
  choices(actions, @(a), &actionText);
  live.stringValue = @(l);
  status.stringValue = @(s);
  capturing = capture;
  for (int i = 0; i < 8; i++) {
    meters[i].doubleValue = (i == 4 || i == 5) ? v[i] : v[i] + 1;
    axisLabels[i].stringValue = [NSString stringWithFormat:@"%s  %+.2f", axes[i], v[i]];
  }
}
void cs_destroy(void) {
  if (keyMonitor)
    [NSEvent removeMonitor:keyMonitor];
  keyMonitor = nil;
  window.delegate = nil;
  [window close];
  window = nil;
  owner = nil;
  devices = slots = actions = nil;
  live = status = nil;
  for (int i = 0; i < 8; i++) {
    meters[i] = nil;
    axisLabels[i] = nil;
  }
  deviceText = nil;
  actionText = nil;
  qr = qw = 0;
}
