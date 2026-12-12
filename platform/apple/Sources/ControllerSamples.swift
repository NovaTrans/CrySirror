// SPDX-License-Identifier: MPL-2.0
import GameController

/// Engine order: 17 pressure buttons, then eight axes, with positive Y up.
/// Optional extended-profile buttons are neutral when absent.
enum ControllerSamples {
    static func values(_ p: GCExtendedGamepad) -> [Float] {
        let buttons: [GCControllerButtonInput?] = [p.buttonA,p.buttonB,p.buttonX,p.buttonY,
            p.leftShoulder,p.rightShoulder,p.leftTrigger,p.rightTrigger,p.buttonOptions,p.buttonMenu,
            p.buttonHome,p.leftThumbstickButton,p.rightThumbstickButton,p.dpad.up,p.dpad.down,p.dpad.left,p.dpad.right]
        var result = buttons.map { $0?.value ?? 0 }
        result += [p.leftThumbstick.xAxis.value,p.leftThumbstick.yAxis.value,
            p.rightThumbstick.xAxis.value,p.rightThumbstick.yAxis.value,p.leftTrigger.value,p.rightTrigger.value,
            p.dpad.xAxis.value,p.dpad.yAxis.value]
        return result
    }
}
