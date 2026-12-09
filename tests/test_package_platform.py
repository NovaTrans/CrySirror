# SPDX-License-Identifier: MPL-2.0
from __future__ import annotations

import os
import unittest
from unittest.mock import patch

from test_tools import module

package_platform = module("package_platform")


class PackagePlatformTests(unittest.TestCase):
    def test_ios_cargo_selects_sdks_per_compiler_target(self):
        for target in ("aarch64-apple-ios", "aarch64-apple-ios-sim"):
            with self.subTest(target=target), patch.dict(
                os.environ, {"SDKROOT": "inherited-sdk"}
            ), patch.object(package_platform, "run") as run:
                package_platform.rust(target, "staticlib")

                self.assertEqual(run.call_args.args[-2:], ("--target", target))
                env = run.call_args.kwargs["env"]
                self.assertNotIn("SDKROOT", env)
                self.assertEqual(env["IPHONEOS_DEPLOYMENT_TARGET"], "16.0")
                self.assertEqual(os.environ["SDKROOT"], "inherited-sdk")

    def test_non_ios_cargo_keeps_inherited_sdk(self):
        for target in (None, "aarch64-apple-darwin"):
            with self.subTest(target=target), patch.dict(
                os.environ, {"SDKROOT": "inherited-sdk"}
            ), patch.object(package_platform, "run") as run:
                package_platform.rust(target, "staticlib")

                self.assertEqual(run.call_args.kwargs["env"]["SDKROOT"], "inherited-sdk")
