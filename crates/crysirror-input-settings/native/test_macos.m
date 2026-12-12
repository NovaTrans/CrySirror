// SPDX-License-Identifier: MPL-2.0
// Standalone native-widget integration test. No OS input is synthesized.
#import "macos.m"
#include <assert.h>
int main(void) {
  @autoreleasepool {
    assert(cs_init());
    assert(!strcmp(physical_key(17), "w"));
    assert(!strcmp(physical_key(30), "a"));
    assert(!strcmp(physical_key(82), "0"));
    double values[8] = {-0.75, 0.5, 0.1, -0.2, 0.8, 0.2, 0, 0};
    cs_update("Keyboard\nTest controller", 1, 2, "South ← East\nEast ← South", "● East: 1.00",
              "Ready", values, 0);
    cs_show();
    assert(cs_visible());
    assert(devices.numberOfItems == 2 && devices.indexOfSelectedItem == 1);
    assert(slots.indexOfSelectedItem == 2 && slots.enabled);
    assert(fabs(meters[0].doubleValue - 0.25) < 0.001);
    assert(fabs(meters[4].doubleValue - 0.8) < 0.001);
    NSMenuItem *settings = NSApp.mainMenu.itemArray[0].submenu.itemArray[0];
    assert([settings.title isEqualToString:@"Settings…"]);
    assert([settings.keyEquivalent isEqualToString:@","]);
    [actions selectItemAtIndex:1];
    [owner rebind:nil];
    int kind, value;
    assert(cs_poll(&kind, &value) && kind == 2 && value == 1);
    [owner swap:nil];
    assert(cs_poll(&kind, &value) && kind == 5);
    [owner windowShouldClose:window];
    assert(cs_poll(&kind, &value) && kind == 7);
    assert(!cs_visible());
    cs_destroy();
    puts("AppKit native widgets: menu, device/profile selection, meters, capture command, conflict "
         "command, close passed");
  }
  return 0;
}
