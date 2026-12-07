// SPDX-License-Identifier: MPL-2.0
// Applied right after rpg_core.js: core methods that address WebGL directly or
// do per-pixel work in script use CrySirror layers and image operations.
(function (global) {
    'use strict';
    var cs = __cs;
    if (typeof WindowLayer !== 'undefined') {
        // The original punches each window into a stencil; here each window is
        // clipped to its opened height and drawn in order.
        WindowLayer.prototype.renderWebGL = function (renderer) {
            if (!this.visible || !this.renderable) return;
            var i, child, w = this.worldTransform;
            for (i = 0; i < this.children.length; i++) {
                child = this.children[i];
                if (child._isWindow && child.visible && child.openness > 0) {
                    var o = child._openness / 255;
                    var x = w.tx + child.x, y = w.ty + child.y + child.height / 2 * (1 - o);
                    renderer.pushClip(renderer._intersect([x, y, child.width, child.height * o]));
                    child.renderWebGL(renderer);
                    renderer.popClip();
                }
            }
            for (i = 0; i < this.children.length; i++) {
                child = this.children[i];
                if (!child._isWindow) child.renderWebGL(renderer);
            }
        };
        WindowLayer.prototype.renderCanvas = WindowLayer.prototype.renderWebGL;
    }
    if (typeof Bitmap !== 'undefined') {
        Bitmap.prototype.rotateHue = function (offset) {
            if (offset && this.width > 0 && this.height > 0) {
                cs('hue', this._canvas._csId, ((offset % 360) + 360) % 360);
                this._setDirty();
            }
        };
        Bitmap.prototype.blur = function () {
            cs('blur', this._canvas._csId);
            this._setDirty();
        };
    }
})(this);
