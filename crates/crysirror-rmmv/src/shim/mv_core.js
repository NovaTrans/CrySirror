// SPDX-License-Identifier: MPL-2.0
// Applied right after rpg_core.js: core methods that address WebGL directly or
// do per-pixel work in script use CrySirror layers and image operations.
(function (global) {
    'use strict';
    var cs = __cs;
    if (typeof WindowLayer !== 'undefined') {
        // The original draws the windows into a filter target, erasing each
        // window's opened rectangle (scissor clear) before drawing it.
        WindowLayer.prototype.renderWebGL = function (renderer) {
            if (!this.visible || !this.renderable || !this.children.length) return;
            var self = this, w = this.worldTransform;
            var wins = this.children.filter(function (c) { return c._isWindow && c.visible && c.openness > 0; });
            var o = renderer._origin();
            var area = new PIXI.Rectangle(Math.floor(w.tx - o[0]), Math.floor(w.ty - o[1]), Math.ceil(this.width), Math.ceil(this.height));
            renderer._windowLayer(this, wins, area, function (win) {
                var h = win.height * win._openness / 255;
                return [w.tx + win.x, w.ty + win.y + win.height / 2 * (1 - win._openness / 255), win.width, h];
            }, function (win) { win.renderWebGL(renderer); });
            for (var j = 0; j < this.children.length; j++) if (!this.children[j]._isWindow) this.children[j].renderWebGL(renderer);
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
