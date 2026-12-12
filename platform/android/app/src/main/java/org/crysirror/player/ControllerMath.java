// SPDX-License-Identifier: MPL-2.0
package org.crysirror.player;
/** Pure normalization shared by live Android input and host-side tests. Y is up. */
final class ControllerMath {
    static float axis(float value, float min, float max, float flat, boolean trigger, boolean invert) {
        if (!Float.isFinite(value) || !Float.isFinite(min) || !Float.isFinite(max) || max <= min) return 0;
        float result;
        if (trigger) result = (value - min) / (max - min);
        else result = value / (value < 0 ? -min : max);
        float dead = Math.max(0, flat) / (trigger ? max - min : Math.max(Math.abs(min), Math.abs(max)));
        if (Math.abs(result) <= dead) result = 0;
        result = Math.max(trigger ? 0 : -1, Math.min(1, result));
        return invert ? -result : result;
    }
}
