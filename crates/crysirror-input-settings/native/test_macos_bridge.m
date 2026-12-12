// SPDX-License-Identifier: MPL-2.0
// Run on the application main thread against the packaged production dylib.
// This exercises the startup-library bridge, not a game or physical controller.
#import <AppKit/AppKit.h>
#include <assert.h>
#include <dlfcn.h>
#include <math.h>
#include <stdint.h>

int main(int argc, const char **argv) {
  @autoreleasepool {
    assert(argc == 2);
    void *library = dlopen(argv[1], RTLD_NOW | RTLD_LOCAL);
    if (!library) {
      fprintf(stderr, "%s\n", dlerror());
      return 1;
    }
    char *(*settings)(uint64_t, const char *, double, double, uint64_t) =
        dlsym(library, "crysirror_desktop_settings");
    void (*release)(char *) = dlsym(library, "crysirror_string_free");
    assert(settings && release);
    for (const char **op = (const char *[]){"show", "poll", "input", "reset", NULL}; *op; op++) {
      char *result = settings(0, *op, 0, 0, 0);
      assert(result);
      NSData *data = [[NSString stringWithUTF8String:result] dataUsingEncoding:NSUTF8StringEncoding];
      NSDictionary *value = [NSJSONSerialization JSONObjectWithData:data options:0 error:NULL];
      assert([value[@"ok"] boolValue]);
      release(result);
    }
    assert(NSApp.windows.count > 0);
    char *invalid = settings(0, "poll", NAN, 0, 0);
    assert(invalid && strstr(invalid, "invalid input coordinates"));
    release(invalid);
    invalid = settings(0, "unknown", 0, 0, 0);
    assert(invalid && strstr(invalid, "unknown native settings operation"));
    release(invalid);
    puts("Packaged macOS settings bridge: startup show/poll/input/reset and invalid requests passed");
    // The production worker remains process-owned; do not unload its code.
  }
  return 0;
}
