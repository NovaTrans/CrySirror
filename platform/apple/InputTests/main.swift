// SPDX-License-Identifier: MPL-2.0
// Standalone macOS GameController test: no UIKit, game data, GPU or physical pad.
import GameController
let first = GCController.withExtendedGamepad()
let second = GCController.withExtendedGamepad()
let a = first.extendedGamepad!, b = second.extendedGamepad!
a.buttonA.setValue(1)
a.leftThumbstick.setValueForXAxis(-0.75, yAxis: 0.5)
a.leftTrigger.setValue(0.4)
b.buttonB.setValue(1)
b.dpad.setValueForXAxis(0, yAxis: -1)
let av = ControllerSamples.values(a), bv = ControllerSamples.values(b)
precondition(av.count == 25 && bv.count == 25)
precondition(av[0] == 1 && av[1] == 0 && bv[0] == 0 && bv[1] == 1)
precondition(av[17] == -0.75 && av[18] == 0.5)
precondition(abs(av[6] - 0.4) < 0.001 && av[21] == av[6])
precondition(bv[14] == 1 && bv[24] == -1)
a.buttonA.setValue(0)
precondition(ControllerSamples.values(a)[0] == 0 && ControllerSamples.values(b)[1] == 1)
print("GameController: two virtual profiles, button/axis/trigger normalization and independent release passed")
