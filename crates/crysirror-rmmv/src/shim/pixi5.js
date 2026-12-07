// SPDX-License-Identifier: MPL-2.0
// PIXI 5 names used by RPG Maker MZ, over the shared PIXI layer.
(function (global) {
    'use strict';
    var PIXI = global.PIXI;
    PIXI.VERSION = '5.3.12-crysirror';
    PIXI.Renderer = PIXI.WebGLRenderer;
    PIXI.AbstractRenderer = PIXI.WebGLRenderer;
    PIXI.Texture.from = PIXI.Texture.from;
    PIXI.BaseTexture.from = PIXI.BaseTexture.from;
    PIXI.Sprite.from = PIXI.Sprite.from;
    PIXI.TilingSprite = PIXI.extras.TilingSprite;
    PIXI.ColorMatrixFilter = PIXI.filters.ColorMatrixFilter;
    PIXI.Ticker = PIXI.ticker.Ticker;
    PIXI.Ticker.shared = PIXI.ticker.shared;
    PIXI.Loader = PIXI.loaders.Loader;
    PIXI.Batch = function () {};
    PIXI.Geometry = function () { this.addAttribute = function () { return this; }; this.addIndex = function () { return this; }; };
    PIXI.Buffer = function () {};
    PIXI.Program = { from: function () { return {}; } };
    PIXI.Shader.from = function () { return new PIXI.Shader(); };
    PIXI.State = function () {};
    PIXI.Mesh = PIXI.Container;
    PIXI.BatchRenderer = PIXI.ObjectRenderer;
    PIXI.Renderer.registerPlugin = function () {};
    PIXI.Application.prototype.start = function () {};
    PIXI.Application.prototype.stop = function () {};
    PIXI.utils.isWebGLSupported = function () { return true; };
})(this);
