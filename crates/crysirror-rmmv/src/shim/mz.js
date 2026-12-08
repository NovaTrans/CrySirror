// SPDX-License-Identifier: MPL-2.0
// RPG Maker MZ runtime libraries replaced by CrySirror: the Effekseer
// runtime (effekseer.min.js 1.52n + effekseer.wasm) over the shared
// crysirror-effekseer player (native `efk` calls). The classes keep the
// original's methods and their quirks: setDynamicInput passes no value,
// loadEffect reads path.lastIndexOf before its type test (an ArrayBuffer
// throws), setCameraLookAtFromVector assigns the global upvecVector.
// drawHandle projects the handle with the context's camera into the WebGL
// viewport the caller set and emits the triangles as ordered mesh layers.
(function (global) {
    'use strict';
    var cs = __cs;
    function unsupported(name) { throw new Error('Effekseer ' + name + ' is not implemented by CrySirror'); }
    function EffekseerHandle(context, native) { this.context = context; this.native = native; }
    var H = EffekseerHandle.prototype;
    function call(h, action) { return cs.apply(null, ['efk', action, h.context.nativeptr, h.native].concat(Array.prototype.slice.call(arguments, 2))); }
    H.stop = function () { call(this, 'stop'); };
    H.stopRoot = function () { call(this, 'stopRoot'); };
    Object.defineProperty(H, 'exists', { get: function () { return !!call(this, 'exists'); } });
    H.setLocation = function (x, y, z) { call(this, 'location', x, y, z); };
    H.setRotation = function (x, y, z) { call(this, 'rotation', x, y, z); };
    H.setScale = function (x, y, z) { call(this, 'scale', x, y, z); };
    H.setMatrix = function (matrixArray) { call(this, 'handleMatrix', Array.prototype.slice.call(matrixArray, 0, 16)); };
    H.setTargetLocation = function (x, y, z) { call(this, 'targetLocation', x, y, z); };
    H.getDynamicInput = function (index) { return call(this, 'getDynamicInput', index); };
    H.setDynamicInput = function (index, value) { call(this, 'dynamicInput', index); };
    H.setPaused = function (paused) { call(this, 'paused', paused); };
    H.setShown = function (shown) { call(this, 'shown', shown); };
    H.setSpeed = function (speed) { call(this, 'speed', speed); };

    function EffekseerEffect(context) {
        this.context = context; this.nativeptr = 0; this.baseDir = ''; this.isLoaded = false;
        this.scale = 1.0; this.resources = []; this.main_buffer = null;
    }
    EffekseerEffect.prototype.getColorImagePaths = function () { return cs('efk', 'colorImages', this.nativeptr); };

    function EffekseerContext() {}
    EffekseerContext.prototype = {
        init: function (webglContext, settings) {
            this.gl = webglContext;
            global.gl = this.gl;
            if (!settings) settings = { instanceMaxCount: 4000, squareMaxCount: 10000 };
            this.nativeptr = cs('efk', 'create', settings.instanceMaxCount);
        },
        update: function (deltaFrames) { if (!deltaFrames) deltaFrames = 1.0; cs('efk', 'update', this.nativeptr, deltaFrames); },
        beginUpdate: function () { cs('efk', 'beginUpdate', this.nativeptr); },
        endUpdate: function () { cs('efk', 'endUpdate', this.nativeptr); },
        updateHandle: function (handle, deltaFrames) { cs('efk', 'updateHandle', this.nativeptr, handle.native, deltaFrames); },
        draw: function () {
            var handles = cs('efk', 'handles', this.nativeptr);
            for (var i = 0; i < handles.length; i++) this.drawHandle({ native: handles[i] });
        },
        beginDraw: function () {}, endDraw: function () {},
        drawHandle: function (handle) {
            var renderer = global.Graphics && Graphics._app && Graphics._app.renderer;
            if (!renderer || !renderer._emit) return;
            var gl = this.gl, vp = gl && gl._csViewport ? gl._csViewport : [0, 0, renderer.width, renderer.height];
            var r = cs('efk', 'draw', this.nativeptr, handle.native, vp[2], vp[3]);
            if (!r) return;
            var m = new PIXI.Matrix();
            for (var i = 0; i < r[1]; i++) renderer._emit(5, r[0], i, 0, vp[2], vp[3], m, vp[0], vp[1], 1, 0, 0xffffff, false, handle, 'efk' + i);
        },
        setProjectionMatrix: function (m) { cs('efk', 'matrix', this.nativeptr, 0, Array.prototype.slice.call(m, 0, 16)); },
        setProjectionPerspective: function (fov, aspect, near, far) { cs('efk', 'perspective', this.nativeptr, fov, aspect, near, far); },
        setProjectionOrthographic: function (width, height, near, far) { cs('efk', 'orthographic', this.nativeptr, width, height, near, far); },
        setCameraMatrix: function (m) { cs('efk', 'matrix', this.nativeptr, 1, Array.prototype.slice.call(m, 0, 16)); },
        setCameraLookAt: function (px, py, pz, tx, ty, tz, ux, uy, uz) { cs('efk', 'lookAt', this.nativeptr, px, py, pz, tx, ty, tz, ux, uy, uz); },
        setCameraLookAtFromVector: function (position, target, upvec) {
            global.upvecVector = typeof global.upvecVector === 'object' ? global.upvecVector : { x: 0, y: 1, z: 0 };
            cs('efk', 'lookAt', this.nativeptr, position.x, position.y, position.z, target.x, target.y, target.z, upvec.x, upvec.y, upvec.z);
        },
        loadEffect: function (path, scale, onload, onerror, redirect) {
            if (scale === undefined) scale = 1.0;
            var effect = new EffekseerEffect(this);
            var dirIndex = path.lastIndexOf('/');
            if (typeof scale === 'function') {
                console.log('Error : second arguments is number from version 1.5');
                effect.scale = 1.0; effect.onload = scale; effect.onerror = onload; effect.redirect = redirect;
            } else {
                effect.scale = scale; effect.onload = onload; effect.onerror = onerror; effect.redirect = redirect;
            }
            if (typeof path === 'string') {
                if (effect.redirect) unsupported('loadEffect redirect');
                effect.baseDir = dirIndex >= 0 ? path.slice(0, dirIndex + 1) : '';
                var r = cs('efk', 'load', path, effect.scale);
                global.setTimeout(function () {
                    if (r[0] === 0) { effect.nativeptr = r[1]; effect.isLoaded = true; if (effect.onload) effect.onload(); }
                    else if (r[0] === 1) { if (effect.onerror !== undefined) effect.onerror('not found', r[1]); }
                    else if (r[0] === 3) { throw new Error('RuntimeError: ' + r[1]); }
                }, 0);
            }
            // An ArrayBuffer path matches neither branch of the original
            // (typeof is never "arraybuffer"): the effect never loads.
            return effect;
        },
        releaseEffect: function (effect) {
            if (effect == null) { console.warn('the effect is null.'); return; }
            if (!effect.isLoaded) { console.warn('the effect has not be loaded yet.'); return; }
            if (effect.nativeptr == null) { console.warn('the effect has been released.'); return; }
            cs('efk', 'release', effect.nativeptr);
            effect.nativeptr = null;
        },
        play: function (effect, x, y, z) {
            if (!effect || !effect.isLoaded) return null;
            if (x === undefined) x = 0;
            if (y === undefined) y = 0;
            if (z === undefined) z = 0;
            var handle = cs('efk', 'play', this.nativeptr, effect.nativeptr, x, y, z);
            return handle >= 0 ? new EffekseerHandle(this, handle) : null;
        },
        stopAll: function () { cs('efk', 'stopAll', this.nativeptr); },
        setResourceLoader: function () { unsupported('setResourceLoader'); },
        getRestInstancesCount: function () { return cs('efk', 'rest', this.nativeptr); },
        isVertexArrayObjectSupported: function () { return true; }
    };
    var defaultContext = null, initialized = false;
    function deprecated(name) {
        return function () { console.warn('deprecated : please use through createContext.'); return defaultContext[name].apply(defaultContext, arguments); };
    }
    var effekseer = {
        // The wasm instantiates asynchronously; contexts exist after onload.
        initRuntime: function (path, onload) { global.setTimeout(function () { initialized = true; onload(); }, 0); },
        createContext: function () { return initialized ? new EffekseerContext() : null; },
        releaseContext: function (context) {
            if (context.nativeptr == null) return;
            cs('efk', 'releaseContext', context.nativeptr);
            context.nativeptr = null;
        },
        init: function (webglContext, settings) {
            console.warn('deprecated : please use through createContext.');
            defaultContext = new EffekseerContext();
            defaultContext.init(webglContext, settings);
        }
    };
    ['update', 'beginUpdate', 'endUpdate', 'updateHandle', 'draw', 'beginDraw', 'endDraw', 'drawHandle', 'setProjectionMatrix', 'setProjectionPerspective', 'setProjectionOrthographic', 'setCameraMatrix', 'setCameraLookAt', 'setCameraLookAtFromVector', 'loadEffect', 'releaseEffect', 'play', 'stopAll', 'setResourceLoader', 'isVertexArrayObjectSupported'].forEach(function (k) { effekseer[k] = deprecated(k); });
    global.effekseer = effekseer;
})(this);

// RPG Maker MZ core methods that address WebGL directly, replaced after
// rmmz_core.js runs: the tilemap layers (own vertex buffers, shader and
// renderer plugin) and the window layer (stencil occlusion).
(function (global) {
    'use strict';
    var cs = __cs;
    global.__afterScript['rmmz_core.js'] = function () {
        if (typeof Tilemap !== 'undefined' && Tilemap.Layer) {
            var L = Tilemap.Layer.prototype;
            L._createVao = function () {};
            L.destroy = function () { if (this._csCanvas) cs('free', 0, this._csCanvas); this._csCanvas = null; };
            var clear = L.clear, addRect = L.addRect, setBitmaps = L.setBitmaps;
            L.clear = function () { clear.call(this); this._csVersion = (this._csVersion || 0) + 1; };
            L.addRect = function () { addRect.apply(this, arguments); this._csVersion = (this._csVersion || 0) + 1; };
            L.setBitmaps = function (b) { setBitmaps.call(this, b); this._csVersion = (this._csVersion || 0) + 1; };
            // Image n of setBitmaps is tile set n; set -1 is a shadow
            // (black at half alpha), as in the original fragment shader.
            L._csOwnBounds = function () {
                var e = this._elements;
                if (!e.length) return null;
                var minX = Infinity, minY = Infinity, maxX = -Infinity, maxY = -Infinity;
                for (var i = 0; i < e.length; i++) { minX = Math.min(minX, e[i][3]); minY = Math.min(minY, e[i][4]); maxX = Math.max(maxX, e[i][3] + e[i][5]); maxY = Math.max(maxY, e[i][4] + e[i][6]); }
                return new PIXI.Rectangle(minX, minY, maxX - minX, maxY - minY);
            };
            L.render = function (renderer) {
                var e = this._elements;
                if (!e.length || !this.visible) return;
                var srcs = this._images.map(function (img) { return __srcOf(img); });
                var key = this._csVersion + ':' + srcs.map(function (s) { return s ? s[0] + '/' + s[1] + '/' + cs('version', s[1]) : '-'; }).join(',');
                if (this._csComposed !== key) {
                    var b = this._csOwnBounds(), flat = [];
                    for (var i = 0; i < e.length; i++) {
                        var it = e[i], set = it[0], x = it[3] - b.x, y = it[4] - b.y;
                        if (set < 0) { flat.push(2, 0, 0, 0, x, y, it[5], it[6], 0.5); continue; }
                        var src = srcs[set];
                        if (!src) continue;
                        flat.push(src[0], src[1], it[1], it[2], x, y, it[5], it[6], 1);
                    }
                    if (!this._csCanvas) this._csCanvas = cs('canvas', 1, 1);
                    this._csW = Math.ceil(b.width); this._csH = Math.ceil(b.height); this._csX = b.x; this._csY = b.y;
                    cs('tiles', this._csCanvas, this._csW, this._csH, flat);
                    this._csComposed = key;
                }
                renderer._emit(0, this._csCanvas, 0, 0, this._csW, this._csH, this.worldTransform, this._csX, this._csY, this.worldAlpha, 0, 0xffffff, false, this, 'tiles');
            };
            Tilemap.Renderer.prototype.initialize = function (renderer) { PIXI.ObjectRenderer.call(this, renderer); };
        }
        if (typeof WindowLayer !== 'undefined') {
            // Windows from the top down, each where no upper window's shape
            // is: equivalent to drawing them bottom-up into a target, each
            // first erasing its shape.
            WindowLayer.prototype.render = function (renderer) {
                if (!this.visible) return;
                var w = this.worldTransform;
                var wins = this.children.filter(function (c) { return c._isWindow && c.visible && c.openness > 0; });
                var top = renderer._targets[renderer._targets.length - 1];
                var area = new PIXI.Rectangle(0, 0, top ? top.w : renderer.width, top ? top.h : renderer.height);
                var o = renderer._origin();
                renderer._windowLayer(this, wins, area, function (win) {
                    var h = (win.height * win._openness) / 255;
                    return [w.a * win.x + w.tx + 0 * o[0], w.d * (win.y + (win.height - h) / 2) + w.ty, win.width * w.a, h * w.d];
                }, function (win) { win.render(renderer); });
                for (var j = 0; j < this.children.length; j++) {
                    var child = this.children[j];
                    if (!child._isWindow && child.visible) child.render(renderer);
                }
            };
        }
    };
})(this);
