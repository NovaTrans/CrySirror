// SPDX-License-Identifier: MPL-2.0
// CrySirror browser layer for RPG Maker MV/MZ: the window, document, canvas,
// image, request, storage, timer and input APIs the core scripts and common
// plugins use. Pixels, files, text and audio go through the native __cs.
(function (global) {
    'use strict';
    var cs = __cs;
    global.window = global;
    // Error stacks (games print e.stack): the engine records none, so the
    // stack is the error's own description.
    if (!('stack' in Error.prototype)) {
        Object.defineProperty(Error.prototype, 'stack', { get: function () { return this.name + ': ' + this.message; }, set: function (v) { Object.defineProperty(this, 'stack', { value: v, writable: true, configurable: true }); }, configurable: true });
    }
    global.self = global;
    global.top = global;
    global.parent = global;
    global.globalThis = global;

    // ---- events -------------------------------------------------------------
    function EventTargetMixin(obj) {
        obj._listeners = {};
        obj.addEventListener = function (type, fn, opts) {
            if (!fn) return;
            (this._listeners[type] = this._listeners[type] || []).push(fn);
        };
        obj.removeEventListener = function (type, fn) {
            var l = this._listeners[type];
            if (l) { var i = l.indexOf(fn); if (i >= 0) l.splice(i, 1); }
        };
        obj.dispatchEvent = function (ev) {
            ev.target = ev.target || this;
            ev.currentTarget = this;
            var l = (this._listeners[ev.type] || []).slice();
            for (var i = 0; i < l.length; i++) {
                try {
                    if (typeof l[i] === 'function') l[i].call(this, ev); else if (l[i] && l[i].handleEvent) l[i].handleEvent(ev);
                } catch (e) { __report(e, 'listener ' + ev.type); }
            }
            var h = this['on' + ev.type];
            if (typeof h === 'function') { try { h.call(this, ev); } catch (e) { __report(e, 'on' + ev.type); } }
            return !ev.defaultPrevented;
        };
        return obj;
    }
    function Event(type, init) {
        this.type = type;
        this.defaultPrevented = false;
        if (init) for (var k in init) this[k] = init[k];
    }
    Event.prototype.preventDefault = function () { this.defaultPrevented = true; };
    Event.prototype.stopPropagation = function () { this.cancelBubble = true; };
    Event.prototype.stopImmediatePropagation = function () { this.cancelBubble = true; };
    global.Event = Event;
    global.CustomEvent = function (type, init) { Event.call(this, type, init); this.detail = init && init.detail; };
    global.CustomEvent.prototype = Object.create(Event.prototype);
    // The session ending unwinds the script stack; it is not a game error.
    function closing(e) { return e && String(e.message || e).indexOf('session closed') >= 0; }
    global.__report = function (e, where) {
        if (closing(e)) throw e;
        cs('log', 3, (where ? where + ': ' : '') + (e && e.stack ? e.message + '\n' + e.stack : e instanceof Error ? cs('errorText', e) : String(e)));
    };
    EventTargetMixin(global);
    global.EventTarget = function () { EventTargetMixin(this); };

    // ---- console --------------------------------------------------------------
    function fmt(args) { return Array.prototype.map.call(args, function (a) { try { return typeof a === 'object' ? JSON.stringify(a) : String(a); } catch (e) { return String(a); } }).join(' '); }
    global.console = {
        log: function () { cs('log', 1, fmt(arguments)); }, info: function () { cs('log', 1, fmt(arguments)); },
        debug: function () {}, trace: function () {}, warn: function () { cs('log', 2, fmt(arguments)); },
        error: function () { cs('log', 3, fmt(arguments)); }, assert: function () {}, time: function () {}, timeEnd: function () {}, group: function () {}, groupEnd: function () {}, table: function () {}
    };
    global.alert = function (m) { cs('log', 2, 'alert: ' + m); };
    global.confirm = function (m) { cs('log', 2, 'confirm: ' + m); return true; };
    global.prompt = function () { return null; };

    // ---- time and timers -----------------------------------------------------
    var frameTime = 0;
    global.performance = { now: function () { return frameTime; }, mark: function () {}, measure: function () {} };
    // Wall-clock time follows the same frame clock as timers and
    // performance.now(), from the real time at start: real time in a window,
    // deterministic in headless runs that step frames faster than real time.
    var RealDate = global.Date, epoch = RealDate.now();
    function ClockDate() {
        if (!(this instanceof ClockDate)) return new RealDate(epoch + frameTime).toString();
        var args = Array.prototype.slice.call(arguments);
        return args.length ? new (Function.prototype.bind.apply(RealDate, [null].concat(args)))() : new RealDate(epoch + frameTime);
    }
    ClockDate.prototype = RealDate.prototype;
    ClockDate.now = function () { return epoch + Math.floor(frameTime); };
    ClockDate.parse = RealDate.parse; ClockDate.UTC = RealDate.UTC;
    global.Date = ClockDate;
    var timers = [], nextTimer = 1, rafQueue = [], nextRaf = 1;
    global.setTimeout = function (fn, ms) {
        var args = Array.prototype.slice.call(arguments, 2);
        var id = nextTimer++;
        timers.push({ id: id, at: frameTime + (+ms || 0), fn: fn, args: args, every: 0 });
        return id;
    };
    global.setInterval = function (fn, ms) {
        var id = global.setTimeout.apply(null, arguments);
        timers[timers.length - 1].every = Math.max(1, +ms || 0);
        return id;
    };
    global.clearTimeout = global.clearInterval = function (id) {
        for (var i = 0; i < timers.length; i++) if (timers[i].id === id) { timers.splice(i, 1); return; }
    };
    global.setImmediate = function (fn) { return global.setTimeout(fn, 0); };
    global.queueMicrotask = function (fn) { Promise.resolve().then(fn); };
    global.requestAnimationFrame = function (cb) { var id = nextRaf++; rafQueue.push({ id: id, cb: cb }); return id; };
    global.cancelAnimationFrame = function (id) { rafQueue = rafQueue.filter(function (r) { return r.id !== id; }); };
    global.webkitRequestAnimationFrame = global.requestAnimationFrame;

    // ---- DOM ------------------------------------------------------------------
    var registry = {};
    function Style() {}
    function Element(tag) {
        EventTargetMixin(this);
        this.tagName = tag.toUpperCase();
        this.nodeName = this.tagName;
        this.style = new Style();
        this.children = [];
        this.childNodes = this.children;
        this.parentNode = null;
        this.attributes = {};
        this.classList = { _c: [], add: function (c) { this._c.push(c); }, remove: function (c) { this._c = this._c.filter(function (x) { return x !== c; }); }, contains: function (c) { return this._c.indexOf(c) >= 0; }, toggle: function () {} };
        this._id = '';
        this.textContent = '';
        this.offsetLeft = 0; this.offsetTop = 0;
    }
    // Node type ELEMENT_NODE (jQuery tests it before touching attributes).
    Element.prototype.nodeType = 1;
    // `className` is the space-separated view of `classList`.
    Object.defineProperty(Element.prototype, 'className', {
        get: function () { return this.classList._c.join(' '); },
        set: function (v) { this.classList._c = String(v == null ? '' : v).split(/\s+/).filter(function (c) { return c; }); }
    });
    Object.defineProperty(Element.prototype, 'id', { get: function () { return this._id; }, set: function (v) { if (this._id) delete registry[this._id]; this._id = v; if (v) registry[v] = this; } });
    Object.defineProperty(Element.prototype, 'innerHTML', { get: function () { return this._html || ''; }, set: function (v) { this._html = v; if (v === '') this.children.length = 0; } });
    Object.defineProperty(Element.prototype, 'firstChild', { get: function () { return this.children[0] || null; } });
    Object.defineProperty(Element.prototype, 'offsetWidth', { get: function () { return this.width || 0; } });
    Object.defineProperty(Element.prototype, 'offsetHeight', { get: function () { return this.height || 0; } });
    Object.defineProperty(Element.prototype, 'clientWidth', { get: function () { return this.width || global.innerWidth; } });
    Object.defineProperty(Element.prototype, 'clientHeight', { get: function () { return this.height || global.innerHeight; } });
    Element.prototype.appendChild = function (c) {
        if (c.parentNode) c.parentNode.removeChild(c);
        this.children.push(c);
        c.parentNode = this;
        if (c.tagName === 'SCRIPT') __runScript(c);
        return c;
    };
    Element.prototype.insertBefore = function (c, ref) {
        if (c.parentNode) c.parentNode.removeChild(c);
        var i = this.children.indexOf(ref);
        if (i < 0) this.children.push(c); else this.children.splice(i, 0, c);
        c.parentNode = this;
        if (c.tagName === 'SCRIPT') __runScript(c);
        return c;
    };
    Element.prototype.removeChild = function (c) {
        var i = this.children.indexOf(c);
        if (i >= 0) this.children.splice(i, 1);
        c.parentNode = null;
        return c;
    };
    Element.prototype.remove = function () { if (this.parentNode) this.parentNode.removeChild(this); };
    Element.prototype.setAttribute = function (k, v) { this.attributes[k] = String(v); if (k === 'id') this.id = v; if (k === 'class') this.className = v; };
    Element.prototype.getAttribute = function (k) { return this.attributes.hasOwnProperty(k) ? this.attributes[k] : null; };
    Element.prototype.removeAttribute = function (k) { delete this.attributes[k]; };
    Element.prototype.hasAttribute = function (k) { return this.attributes.hasOwnProperty(k); };
    // Attribute nodes (Attr): a node owned by an element reads and writes
    // that element's attribute; a detached one (createAttribute) its value.
    function Attr(name, owner) { this.name = this.nodeName = String(name); this.ownerElement = owner || null; this._value = ''; this.specified = true; this.nodeType = 2; }
    Object.defineProperty(Attr.prototype, 'value', {
        get: function () { return this.ownerElement ? (this.ownerElement.getAttribute(this.name) || '') : this._value; },
        set: function (v) { if (this.ownerElement) this.ownerElement.setAttribute(this.name, v); else this._value = String(v); }
    });
    Object.defineProperty(Attr.prototype, 'nodeValue', { get: function () { return this.value; }, set: function (v) { this.value = v; } });
    global.Attr = Attr;
    Element.prototype.getAttributeNode = function (k) { return this.attributes.hasOwnProperty(k) ? new Attr(k, this) : null; };
    Element.prototype.setAttributeNode = function (a) { var v = a.value; a.ownerElement = this; this.setAttribute(a.name, v); return null; };
    Object.defineProperty(Element.prototype, 'ownerDocument', { get: function () { return global.document; } });
    Element.prototype.getBoundingClientRect = function () { return { left: 0, top: 0, x: 0, y: 0, width: this.width || global.innerWidth, height: this.height || global.innerHeight, right: this.width || global.innerWidth, bottom: this.height || global.innerHeight }; };
    Element.prototype.focus = function () {};
    Element.prototype.blur = function () {};
    Element.prototype.click = function () {};
    Element.prototype.querySelector = function () { return null; };
    Element.prototype.querySelectorAll = function () { return []; };
    Element.prototype.getElementsByTagName = function (t) { t = t.toUpperCase(); return this.children.filter(function (c) { return c.tagName === t; }); };
    Element.prototype.requestFullscreen = function () { return Promise.resolve(); };
    global.Element = global.HTMLElement = Element;

    global.__runScript = function (el) {
        var url = el.src || el.attributes.src;
        if (!url) { if (el.text || el.textContent) { try { (0, eval)(el.text || el.textContent); } catch (e) { __report(e, 'inline script'); } } return; }
        var code = cs('read', url, 'text');
        if (code === null) {
            cs('log', 2, 'script not found: ' + url);
            global.setTimeout(function () { el.dispatchEvent(new Event('error')); }, 0);
            return;
        }
        if (__replaced(url)) { __replacement(url); global.setTimeout(function () { el.dispatchEvent(new Event('load')); }, 0); return; }
        var prev = document.currentScript;
        document.currentScript = el;
        try { (0, eval)(code + '\n//# sourceURL=' + url); } catch (e) { __report(e, url); }
        document.currentScript = prev;
        var base = String(url).split('/').pop().toLowerCase();
        if (afterScript[base]) { try { afterScript[base](); } catch (e) { __report(e, 'after ' + base); } }
        global.setTimeout(function () { el.dispatchEvent(new Event('load')); }, 0);
    };
    global.__replaced = function (url) {
        var n = String(url).split('/').pop().toLowerCase();
        return __cs('replaced', n);
    };

    // Page scripts: present in the document, already executed by the host.
    global.__registerScript = function (src) {
        var el = new Element('script');
        el.src = src;
        el.attributes.src = src;
        body.children.push(el);
        el.parentNode = body;
        document.currentScript = el;
    };
    // Overrides applied right after a named game script has run.
    var afterScript = {};
    global.__afterScript = afterScript;
    // Native implementations installed in place of a replaced library.
    var replacements = {};
    global.__provide = function (name, install) { replacements[name] = install; };
    global.__replacement = function (url) {
        var n = String(url).split('/').pop().toLowerCase().replace('.min.js', '.js');
        if (replacements[n] && !replacements[n].done) { replacements[n].done = true; replacements[n](); }
    };
    var body = new Element('body'), head = new Element('head'), html = new Element('html');
    html.appendChild(head); html.appendChild(body);
    var document = EventTargetMixin({
        nodeType: 9,
        createAttribute: function (name) { return new Attr(name, null); },
        body: body, head: head, documentElement: html, readyState: 'complete', currentScript: null, hidden: false, visibilityState: 'visible', title: '',
        cookie: '', characterSet: 'UTF-8', fullscreenElement: null, fullscreenEnabled: true,
        createElement: function (tag) {
            tag = String(tag).toLowerCase();
            if (tag === 'canvas') return new HTMLCanvasElement();
            if (tag === 'img') return new Image();
            if (tag === 'audio') return new Audio();
            if (tag === 'video') return new HTMLVideoElement();
            return new Element(tag);
        },
        createElementNS: function (ns, tag) { return document.createElement(tag); },
        createTextNode: function (t) { var e = new Element('#text'); e.textContent = t; return e; },
        createDocumentFragment: function () { return new Element('#fragment'); },
        getElementById: function (id) { return registry[id] || null; },
        getElementsByTagName: function (t) { t = t.toUpperCase(); if (t === 'BODY') return [body]; if (t === 'HEAD') return [head]; return body.getElementsByTagName(t); },
        querySelector: function (sel) { if (sel && sel[0] === '#') return registry[sel.slice(1)] || null; if (sel === 'body') return body; return null; },
        querySelectorAll: function () { return []; },
        exitFullscreen: function () { return Promise.resolve(); },
        hasFocus: function () { return true; },
        fonts: { ready: Promise.resolve(), load: function () { return Promise.resolve([]); }, check: function () { return true; }, add: function () {}, forEach: function () {} },
    });
    // `fonts.ready` resolves to the FontFaceSet itself (MV keeps it for check()).
    document.fonts.ready = Promise.resolve(document.fonts);
    global.document = document;
    global.HTMLDocument = function () {};

    // ---- canvas ---------------------------------------------------------------
    // The 2D context keeps its readable attributes here and sends the drawing
    // state to the native context (shared canvas2d raster) before operations.
    function HTMLCanvasElement() {
        Element.call(this, 'canvas');
        this._w = 300; this._h = 150;
        this._csId = cs('canvas', 300, 150);
        this._ctx = null;
    }
    HTMLCanvasElement.prototype = Object.create(Element.prototype);
    Object.defineProperty(HTMLCanvasElement.prototype, 'width', { get: function () { return this._w; }, set: function (v) { v = Math.max(0, Math.floor(+v || 0)); this._w = v; cs('resize', this._csId, v, this._h); if (this._ctx) this._ctx._reset(); } });
    Object.defineProperty(HTMLCanvasElement.prototype, 'height', { get: function () { return this._h; }, set: function (v) { v = Math.max(0, Math.floor(+v || 0)); this._h = v; cs('resize', this._csId, this._w, v); if (this._ctx) this._ctx._reset(); } });
    HTMLCanvasElement.prototype.getContext = function (type) {
        if (type === '2d') { if (!this._ctx) this._ctx = new CanvasRenderingContext2D(this); return this._ctx; }
        if (type === 'webgl' || type === 'experimental-webgl' || type === 'webgl2') return global.__webglContext ? global.__webglContext(this, type) : null;
        return null;
    };
    HTMLCanvasElement.prototype.toDataURL = function (type) {
        var buf = cs('png', this._csId);
        return 'data:image/png;base64,' + (buf ? __base64(new Uint8Array(buf)) : '');
    };
    HTMLCanvasElement.prototype.toBlob = function (cb, type) { var buf = cs('png', this._csId); var b = new Blob(buf ? [buf] : [], { type: 'image/png' }); global.setTimeout(function () { cb(b); }, 0); };
    HTMLCanvasElement.prototype.captureStream = function () { return {}; };
    global.HTMLCanvasElement = HTMLCanvasElement;
    global.OffscreenCanvas = function (w, h) { var c = new HTMLCanvasElement(); c.width = w; c.height = h; return c; };

    function srcOf(img) {
        if (!img) return null;
        if (img._csId !== undefined && img instanceof HTMLCanvasElement) return [0, img._csId, img._w, img._h];
        if (img._csImage) return [1, img._csImage, img.width, img.height];
        if (img.canvas && img.canvas._csId !== undefined) return [0, img.canvas._csId, img.canvas._w, img.canvas._h];
        if (img._csCanvas) return [0, img._csCanvas, img.width, img.height];
        if (img._csFrame) return img._csFrame();
        return null;
    }
    global.__srcOf = srcOf;

    // CSS font shorthand: [style] [variant] [weight] [stretch] size[/line-height] family.
    function parseFont(f) {
        var m = /^\s*((?:(?:normal|italic|oblique|small-caps|bold|bolder|lighter|[1-9]00|(?:ultra-|extra-|semi-)?(?:condensed|expanded))\s+)*)([\d.]+)(px|pt|em|rem|%)?(?:\s*\/\s*[\d.]+\w*)?\s+(.+)$/i.exec(String(f));
        if (!m) return null;
        var size = parseFloat(m[2]), unit = (m[3] || 'px').toLowerCase();
        if (unit === 'pt') size = size * 4 / 3; else if (unit === 'em' || unit === 'rem') size *= 16; else if (unit === '%') size = size * 16 / 100;
        var pre = m[1].toLowerCase();
        return { size: size, family: m[4].trim(), bold: /\bbold\b|\bbolder\b|\b[6-9]00\b/.test(pre), italic: /\bitalic\b|\boblique\b/.test(pre) };
    }
    function serializeColor(c) {
        if (c[3] === 255) return '#' + ((1 << 24) | (c[0] << 16) | (c[1] << 8) | c[2]).toString(16).slice(1);
        var a = c[3] / 255, t = a.toFixed(2);
        if (Math.round(parseFloat(t) * 255) !== c[3]) t = a.toFixed(3);
        return 'rgba(' + c[0] + ', ' + c[1] + ', ' + c[2] + ', ' + parseFloat(t) + ')';
    }
    function CanvasGradient(kind, args) { this._k = kind; this._a = args; this._stops = []; }
    CanvasGradient.prototype.addColorStop = function (t, c) {
        t = +t;
        if (!(t >= 0 && t <= 1)) throw new RangeError('IndexSizeError: offset ' + t);
        var parsed = cs('color', String(c));
        if (!parsed) throw new SyntaxError('SyntaxError: color ' + c);
        this._stops.push(t, serializeColor(parsed));
        this._ver = (this._ver || 0) + 1;
    };
    CanvasGradient.prototype._spec = function () { return [this._k].concat(this._a, [this._stops.slice()]); };
    function CanvasPattern(img, rep) { this._src = srcOf(img); this._rep = rep || 'repeat'; this._m = [1, 0, 0, 1, 0, 0]; }
    CanvasPattern.prototype.setTransform = function (m) { if (m) this._m = [m.a !== undefined ? m.a : 1, m.b || 0, m.c || 0, m.d !== undefined ? m.d : 1, m.e || 0, m.f || 0]; };
    CanvasPattern.prototype._spec = function () { return this._src ? ['pattern', this._src[0], this._src[1], this._rep].concat(this._m) : 'transparent'; };
    global.CanvasGradient = CanvasGradient;
    global.CanvasPattern = CanvasPattern;

    function Path2D(src) {
        this._ops = [];
        if (src instanceof Path2D) this._ops = src._ops.slice();
        else if (typeof src === 'string') cs('log', 2, 'Path2D SVG path data is not supported');
    }
    ['moveTo', 'lineTo', 'quadraticCurveTo', 'bezierCurveTo', 'arc', 'arcTo', 'ellipse', 'rect', 'roundRect', 'closePath'].forEach(function (n) {
        Path2D.prototype[n] = function () { this._ops.push([n, Array.prototype.slice.call(arguments)]); };
    });
    Path2D.prototype.addPath = function (p) { if (p && p._ops) this._ops.push.apply(this._ops, p._ops); };
    global.Path2D = Path2D;

    var COMPOSITES = ['source-over', 'source-in', 'source-out', 'source-atop', 'destination-over', 'destination-in', 'destination-out', 'destination-atop', 'lighter', 'copy', 'xor', 'multiply', 'screen', 'overlay', 'darken', 'lighten', 'color-dodge', 'color-burn', 'hard-light', 'soft-light', 'difference', 'exclusion', 'hue', 'saturation', 'color', 'luminosity'];
    function defaults() {
        return { fillStyle: '#000000', strokeStyle: '#000000', globalAlpha: 1, globalCompositeOperation: 'source-over', lineWidth: 1, lineCap: 'butt', lineJoin: 'miter', miterLimit: 10, lineDashOffset: 0, dash: [],
            imageSmoothingEnabled: true, imageSmoothingQuality: 'low', shadowColor: 'rgba(0, 0, 0, 0)', shadowBlur: 0, shadowOffsetX: 0, shadowOffsetY: 0,
            font: '10px sans-serif', textAlign: 'start', textBaseline: 'alphabetic', direction: 'inherit', filter: 'none', letterSpacing: '0px', m: [1, 0, 0, 1, 0, 0] };
    }
    function CanvasRenderingContext2D(canvas) { this.canvas = canvas; this._reset(); }
    var CRC = CanvasRenderingContext2D.prototype;
    CRC._reset = function () { this._s = defaults(); this._stack = []; this._dirty = true; this._path = []; };
    function num(v) { v = +v; return isFinite(v) ? v : null; }
    function attr(name, check) {
        Object.defineProperty(CRC, name, { get: function () { return this._s[name]; }, set: function (v) { var r = check.call(this, v); if (r !== undefined) { this._s[name] = r; this._dirty = true; } }, configurable: true });
    }
    function styleCheck(v) {
        if (v instanceof CanvasGradient || v instanceof CanvasPattern) return v;
        var c = cs('color', String(v));
        return c ? serializeColor(c) : undefined;
    }
    attr('fillStyle', styleCheck);
    attr('strokeStyle', styleCheck);
    attr('globalAlpha', function (v) { v = num(v); return v !== null && v >= 0 && v <= 1 ? v : undefined; });
    attr('globalCompositeOperation', function (v) { return COMPOSITES.indexOf(String(v)) >= 0 ? String(v) : undefined; });
    attr('lineWidth', function (v) { v = num(v); return v !== null && v > 0 ? v : undefined; });
    attr('lineCap', function (v) { return ['butt', 'round', 'square'].indexOf(v) >= 0 ? v : undefined; });
    attr('lineJoin', function (v) { return ['miter', 'round', 'bevel'].indexOf(v) >= 0 ? v : undefined; });
    attr('miterLimit', function (v) { v = num(v); return v !== null && v > 0 ? v : undefined; });
    attr('lineDashOffset', function (v) { return num(v) === null ? undefined : +v; });
    attr('imageSmoothingEnabled', function (v) { return !!v; });
    attr('imageSmoothingQuality', function (v) { return ['low', 'medium', 'high'].indexOf(v) >= 0 ? v : undefined; });
    attr('shadowColor', function (v) { var c = cs('color', String(v)); return c ? serializeColor(c) : undefined; });
    attr('shadowBlur', function (v) { v = num(v); return v !== null && v >= 0 ? v : undefined; });
    attr('shadowOffsetX', function (v) { return num(v) === null ? undefined : +v; });
    attr('shadowOffsetY', function (v) { return num(v) === null ? undefined : +v; });
    attr('font', function (v) { return parseFont(v) ? String(v) : undefined; });
    attr('textAlign', function (v) { return ['start', 'end', 'left', 'right', 'center'].indexOf(v) >= 0 ? v : undefined; });
    attr('textBaseline', function (v) { return ['top', 'hanging', 'middle', 'alphabetic', 'ideographic', 'bottom'].indexOf(v) >= 0 ? v : undefined; });
    attr('direction', function (v) { return ['ltr', 'rtl', 'inherit'].indexOf(v) >= 0 ? v : undefined; });
    attr('filter', function (v) { return String(v); });
    attr('letterSpacing', function (v) { return String(v); });
    // Vendor-prefixed smoothing flags alias the standard one.
    ['webkitImageSmoothingEnabled', 'mozImageSmoothingEnabled', 'msImageSmoothingEnabled', 'oImageSmoothingEnabled'].forEach(function (n) {
        Object.defineProperty(CRC, n, { get: function () { return this.imageSmoothingEnabled; }, set: function (v) { this.imageSmoothingEnabled = v; } });
    });
    function spec(v) { return v && v._spec ? v._spec() : v; }
    CRC._sync = function () {
        if (!this._dirty) return;
        var s = this._s, m = s.m;
        cs('ctx', 'state', this.canvas._csId, spec(s.fillStyle), spec(s.strokeStyle), s.globalAlpha, s.globalCompositeOperation, s.lineWidth, s.lineCap, s.lineJoin, s.miterLimit, s.dash, s.lineDashOffset,
            s.imageSmoothingEnabled, s.shadowColor, s.shadowBlur, s.shadowOffsetX, s.shadowOffsetY, m[0], m[1], m[2], m[3], m[4], m[5]);
        this._dirty = false;
    };
    CRC._op = function (op) {
        this._sync();
        var args = ['ctx', op, this.canvas._csId];
        for (var i = 1; i < arguments.length; i++) args.push(arguments[i]);
        return cs.apply(null, args);
    };
    CRC.save = function () {
        if (this._stack.length >= 1024) return;
        var copy = {}; for (var k in this._s) copy[k] = this._s[k];
        copy.m = this._s.m.slice(); copy.dash = this._s.dash.slice();
        this._stack.push(copy);
        this._op('save');
    };
    CRC.restore = function () {
        var s = this._stack.pop();
        if (!s) return;
        this._s = s; this._dirty = true;
        this._op('restore');
    };
    CRC.reset = function () { this._reset(); cs('resize', this.canvas._csId, this.canvas._w, this.canvas._h); };
    // ---- transforms ----
    CRC.setTransform = function (a, b, c, d, e, f) {
        if (a && typeof a === 'object') { var o = a; a = o.a; b = o.b; c = o.c; d = o.d; e = o.e; f = o.f; }
        else if (a === undefined) { a = 1; b = 0; c = 0; d = 1; e = 0; f = 0; }
        var v = [a, b, c, d, e, f].map(Number);
        if (v.every(isFinite)) { this._s.m = v; this._dirty = true; }
    };
    CRC.resetTransform = function () { this.setTransform(1, 0, 0, 1, 0, 0); };
    CRC.getTransform = function () { var m = this._s.m; return new DOMMatrix([m[0], m[1], m[2], m[3], m[4], m[5]]); };
    CRC.transform = function (a, b, c, d, e, f) {
        var v = [a, b, c, d, e, f].map(Number);
        if (!v.every(isFinite)) return;
        var t = this._s.m;
        this._s.m = [t[0] * a + t[2] * b, t[1] * a + t[3] * b, t[0] * c + t[2] * d, t[1] * c + t[3] * d, t[0] * e + t[2] * f + t[4], t[1] * e + t[3] * f + t[5]];
        this._dirty = true;
    };
    CRC.translate = function (x, y) { this.transform(1, 0, 0, 1, x, y); };
    CRC.scale = function (x, y) { this.transform(x, 0, 0, y, 0, 0); };
    CRC.rotate = function (r) { var c = Math.cos(r), s = Math.sin(r); this.transform(c, s, -s, c, 0, 0); };
    // ---- paths ----
    CRC.beginPath = function () { this._op('begin'); };
    CRC.closePath = function () { this._op('close'); };
    CRC.moveTo = function (x, y) { this._op('move', +x, +y); };
    CRC.lineTo = function (x, y) { this._op('line', +x, +y); };
    CRC.quadraticCurveTo = function (cx, cy, x, y) { this._op('quad', +cx, +cy, +x, +y); };
    CRC.bezierCurveTo = function (a, b, c, d, x, y) { this._op('cubic', +a, +b, +c, +d, +x, +y); };
    CRC.arc = function (x, y, r, a0, a1, ccw) { if (+r < 0) throw new RangeError('IndexSizeError: radius'); this._op('arc', +x, +y, +r, +a0, +a1, !!ccw); };
    CRC.arcTo = function (x1, y1, x2, y2, r) { if (+r < 0) throw new RangeError('IndexSizeError: radius'); this._op('arcTo', +x1, +y1, +x2, +y2, +r); };
    CRC.ellipse = function (x, y, rx, ry, rot, a0, a1, ccw) { if (+rx < 0 || +ry < 0) throw new RangeError('IndexSizeError: radius'); this._op('ellipse', +x, +y, +rx, +ry, +rot, +a0, +a1, !!ccw); };
    CRC.rect = function (x, y, w, h) { this._op('rect', +x, +y, +w, +h); };
    CRC.roundRect = function (x, y, w, h, radii) {
        var r = radii === undefined ? [0] : (Array.isArray(radii) ? radii : [radii]);
        r = r.map(function (v) { return typeof v === 'object' ? +v.x || 0 : +v; });
        var c = r.length === 1 ? [r[0], r[0], r[0], r[0]] : r.length === 2 ? [r[0], r[1], r[0], r[1]] : r.length === 3 ? [r[0], r[1], r[2], r[1]] : r;
        this._op('roundRect', +x, +y, +w, +h, c[0], c[1], c[2], c[3]);
    };
    CRC._replay = function (p) {
        var map = { moveTo: 'move', lineTo: 'line', quadraticCurveTo: 'quad', bezierCurveTo: 'cubic', arcTo: 'arcTo', closePath: 'close' };
        this._op('begin');
        for (var i = 0; i < p._ops.length; i++) {
            var o = p._ops[i];
            if (map[o[0]]) this._op.apply(this, [map[o[0]]].concat(o[1]));
            else this[o[0]].apply(this, o[1]);
        }
    };
    // Path2D arguments replace the default path for the call (the default path
    // is not retained across such a call).
    function rule(v) { return v === 'evenodd'; }
    CRC.fill = function (a, b) { if (a instanceof Path2D) { this._replay(a); this._op('fill', rule(b)); this._op('begin'); } else this._op('fill', rule(a)); };
    CRC.stroke = function (p) { if (p instanceof Path2D) { this._replay(p); this._op('stroke'); this._op('begin'); } else this._op('stroke'); };
    CRC.clip = function (a, b) { if (a instanceof Path2D) { this._replay(a); this._op('clip', rule(b)); this._op('begin'); } else this._op('clip', rule(a)); };
    CRC.isPointInPath = function (a, b, c, d) {
        if (a instanceof Path2D) { this._replay(a); var r = this._op('inPath', +b, +c, rule(d)); this._op('begin'); return r; }
        return this._op('inPath', +a, +b, rule(c));
    };
    CRC.isPointInStroke = function () { return false; };
    CRC.fillRect = function (x, y, w, h) { this._op('fillRect', +x, +y, +w, +h); };
    CRC.strokeRect = function (x, y, w, h) { this._op('strokeRect', +x, +y, +w, +h); };
    CRC.clearRect = function (x, y, w, h) { this._op('clearRect', +x, +y, +w, +h); };
    CRC.setLineDash = function (d) {
        d = Array.prototype.slice.call(d || []).map(Number);
        if (!d.every(function (v) { return isFinite(v) && v >= 0; })) return;
        this._s.dash = d.length % 2 ? d.concat(d) : d; this._dirty = true;
    };
    CRC.getLineDash = function () { return this._s.dash.slice(); };
    CRC.createLinearGradient = function (x0, y0, x1, y1) { return new CanvasGradient('linear', [+x0, +y0, +x1, +y1]); };
    CRC.createRadialGradient = function (x0, y0, r0, x1, y1, r1) { if (r0 < 0 || r1 < 0) throw new RangeError('IndexSizeError: radius'); return new CanvasGradient('radial', [+x0, +y0, +r0, +x1, +y1, +r1]); };
    CRC.createConicGradient = function () { return new CanvasGradient('linear', [0, 0, 1, 0]); };
    CRC.createPattern = function (img, rep) { var p = new CanvasPattern(img, rep === null || rep === '' ? 'repeat' : rep); return p._src ? p : null; };
    var videoCopyWarned = false;
    CRC.drawImage = function (img, a, b, c, d, e, f, g, h) {
        var src = srcOf(img);
        if (!src) return;
        // Video pictures live on the host media service, not in the worker.
        if (src[0] === 6) { if (!videoCopyWarned) { videoCopyWarned = true; cs('log', 3, 'drawImage of a video element into a 2D canvas is not implemented'); } return; }
        var sx, sy, sw, sh, dx, dy, dw, dh, n = arguments.length;
        if (n <= 3) { sx = 0; sy = 0; sw = src[2]; sh = src[3]; dx = a; dy = b; dw = sw; dh = sh; }
        else if (n <= 5) { sx = 0; sy = 0; sw = src[2]; sh = src[3]; dx = a; dy = b; dw = c; dh = d; }
        else { sx = a; sy = b; sw = c; sh = d; dx = e; dy = f; dw = g; dh = h; }
        this._op('drawImage', src[0], src[1], +sx, +sy, +sw, +sh, +dx, +dy, +dw, +dh);
    };
    // ---- text ----
    // Host font metrics [ascent, descent (negative), line height] per font.
    var fontMetricCache = {};
    function textFont(s) {
        var f = parseFont(s.font) || { size: 10, family: 'sans-serif' };
        var family = __fontFamilies(f.family, f.bold, f.italic), size = Math.max(1, Math.round(f.size)), key = family + '/' + size;
        var m = fontMetricCache[key] || (fontMetricCache[key] = cs('fontMetrics', family, size));
        // The em box: ascent and descent scaled to sum to the font size.
        var a = m[0], d = -m[1], ea = a + d > 0 ? size * a / (a + d) : size;
        return { family: family, size: size, ascent: a, descent: d, emAscent: ea, emDescent: size - ea };
    }
    // Height of the textBaseline line above the alphabetic baseline, as
    // Chromium places it (TextMetrics::GetFontBaseline): the em box top,
    // 80% of the ascent for hanging, the em box middle, the em box bottom.
    function baselineOffset(baseline, t) {
        switch (baseline) {
            case 'top': return t.emAscent;
            case 'hanging': return t.ascent * 0.8;
            case 'middle': return (t.emAscent - t.emDescent) / 2;
            case 'bottom': case 'ideographic': return -t.emDescent;
            default: return 0;
        }
    }
    CRC._text = function (text, x, y, maxWidth, stroke) {
        var t = textFont(this._s);
        var align = this._s.textAlign;
        if (align === 'start') align = this._s.direction === 'rtl' ? 'right' : 'left';
        else if (align === 'end') align = this._s.direction === 'rtl' ? 'left' : 'right';
        if (maxWidth !== undefined && !(+maxWidth > 0)) return;
        this._op('text', String(text).replace(/[\t\n\f\r]/g, ' '), +x, +y + baselineOffset(this._s.textBaseline, t), t.family, t.size, align, maxWidth === undefined ? 0 : +maxWidth, stroke);
    };
    CRC.fillText = function (t, x, y, w) { this._text(t, x, y, w, false); };
    CRC.strokeText = function (t, x, y, w) { this._text(t, x, y, w, true); };
    // Vertical metrics are distances from the current textBaseline line
    // (font box ascent/descent rounded as Chromium's font metrics are). The
    // actual (ink) box is the font box: glyph bounds are not measured.
    CRC.measureText = function (text) {
        var t = textFont(this._s), off = baselineOffset(this._s.textBaseline, t);
        var w = cs('measure', t.family, t.size, String(text));
        var fa = Math.round(t.ascent), fd = Math.round(t.descent);
        return { width: w, actualBoundingBoxLeft: 0, actualBoundingBoxRight: w,
            actualBoundingBoxAscent: t.ascent - off, actualBoundingBoxDescent: t.descent + off,
            fontBoundingBoxAscent: fa - off, fontBoundingBoxDescent: fd + off,
            emHeightAscent: t.emAscent - off, emHeightDescent: t.emDescent + off,
            alphabeticBaseline: -off, hangingBaseline: t.ascent * 0.8 - off, ideographicBaseline: -t.emDescent - off };
    };
    // ---- pixels ----
    CRC.getImageData = function (x, y, w, h) {
        x = Math.floor(+x); y = Math.floor(+y); w = Math.floor(+w); h = Math.floor(+h);
        if (!w || !h) throw new RangeError('IndexSizeError: getImageData size');
        if (w < 0) { x += w; w = -w; }
        if (h < 0) { y += h; h = -h; }
        var buf = this._op('getImageData', x, y, w, h);
        return new ImageData(new Uint8ClampedArray(buf), w, h);
    };
    CRC.putImageData = function (img, x, y, dx, dy, dw, dh) {
        var d = img.data, buf = d.buffer.slice(d.byteOffset, d.byteOffset + d.byteLength);
        if (arguments.length >= 7) this._op('putImageData', buf, img.width, img.height, Math.floor(+x), Math.floor(+y), Math.floor(+dx), Math.floor(+dy), Math.floor(+dw), Math.floor(+dh));
        else this._op('putImageData', buf, img.width, img.height, Math.floor(+x), Math.floor(+y));
    };
    CRC.createImageData = function (w, h) { if (w && w.width !== undefined) { h = w.height; w = w.width; } return new ImageData(Math.abs(Math.floor(w)), Math.abs(Math.floor(h))); };
    CRC.getContextAttributes = function () { return { alpha: true, desynchronized: false, colorSpace: 'srgb', willReadFrequently: false }; };
    CRC.drawFocusIfNeeded = CRC.scrollPathIntoView = function () {};
    global.CanvasRenderingContext2D = CanvasRenderingContext2D;
    global.ImageData = function (data, w, h) {
        if (typeof data === 'number') { h = w; w = data; data = new Uint8ClampedArray(w * h * 4); }
        else if (h === undefined) h = data.length / 4 / w;
        this.data = data; this.width = w; this.height = h; this.colorSpace = 'srgb';
    };
    function DOMMatrix(init) {
        var m = Array.isArray(init) && init.length === 6 ? init : [1, 0, 0, 1, 0, 0];
        this.a = m[0]; this.b = m[1]; this.c = m[2]; this.d = m[3]; this.e = m[4]; this.f = m[5];
        this.is2D = true; this.isIdentity = this.a === 1 && this.b === 0 && this.c === 0 && this.d === 1 && this.e === 0 && this.f === 0;
    }
    DOMMatrix.prototype.multiply = function (o) { return new DOMMatrix([this.a * o.a + this.c * o.b, this.b * o.a + this.d * o.b, this.a * o.c + this.c * o.d, this.b * o.c + this.d * o.d, this.a * o.e + this.c * o.f + this.e, this.b * o.e + this.d * o.f + this.f]); };
    DOMMatrix.prototype.inverse = function () { var det = this.a * this.d - this.b * this.c; return new DOMMatrix([this.d / det, -this.b / det, -this.c / det, this.a / det, (this.c * this.f - this.d * this.e) / det, (this.b * this.e - this.a * this.f) / det]); };
    DOMMatrix.prototype.transformPoint = function (p) { return { x: this.a * p.x + this.c * p.y + this.e, y: this.b * p.x + this.d * p.y + this.f, z: 0, w: 1 }; };
    global.DOMMatrix = global.DOMMatrixReadOnly = DOMMatrix;
    global.__base64 = function (u8) { var s = ''; for (var i = 0; i < u8.length; i += 8192) s += String.fromCharCode.apply(null, u8.subarray(i, i + 8192)); return btoa(s); };

    // ---- fonts ------------------------------------------------------------------
    var fontFiles = {};
    // Families in order with their @font-face files; bold/italic faces are
    // tried first as "<family> Bold" style names.
    global.__fontFamilies = function (family, bold, italic) {
        var names = String(family).split(',').map(function (s) { return s.trim().replace(/^['"]|['"]$/g, ''); });
        var out = [], suffix = (bold ? ' Bold' : '') + (italic ? ' Italic' : '');
        names.forEach(function (n) {
            if (suffix) out.push(n + suffix);
            out.push(n);
            if (fontFiles[n]) out.push(fontFiles[n]);
        });
        return out.join(',');
    };
    global.FontFace = function (family, source) {
        this.family = family;
        this.status = 'loaded';
        var m = /url\(["']?([^"')]+)["']?\)/.exec(String(source));
        if (m) fontFiles[family] = m[1].split('/').pop().replace(/\.[^.]*$/, '');
        this.loaded = Promise.resolve(this);
    };
    global.FontFace.prototype.load = function () { return Promise.resolve(this); };
    // CSS @font-face rules from gamefont.css (MV).
    (function () {
        var css = cs('read', 'fonts/gamefont.css', 'text');
        if (!css) return;
        var re = /@font-face\s*{([^}]*)}/g, m;
        while ((m = re.exec(css))) {
            var fam = /font-family\s*:\s*['"]?([^;'"]+)['"]?/.exec(m[1]);
            var url = /url\(["']?([^"')]+)["']?\)/.exec(m[1]);
            if (fam && url) fontFiles[fam[1].trim()] = url[1].split('/').pop().replace(/\.[^.]*$/, '');
        }
    })();

    // ---- images --------------------------------------------------------------
    var blobs = {}, nextBlob = 1;
    global.Blob = function (parts, opts) {
        var total = 0, list = [];
        (parts || []).forEach(function (p) {
            var u8;
            if (p instanceof ArrayBuffer) u8 = new Uint8Array(p);
            else if (p && p.buffer) u8 = new Uint8Array(p.buffer, p.byteOffset, p.byteLength);
            else if (p && p._buf) u8 = new Uint8Array(p._buf);
            else if (typeof p === 'string') { var e = unescape(encodeURIComponent(p)); u8 = new Uint8Array(e.length); for (var j = 0; j < e.length; j++) u8[j] = e.charCodeAt(j); }
            else u8 = new Uint8Array(0);
            list.push(u8); total += u8.length;
        });
        var out = new Uint8Array(total), o = 0;
        list.forEach(function (u) { out.set(u, o); o += u.length; });
        this._buf = out.buffer;
        this.size = total;
        this.type = (opts && opts.type) || '';
    };
    // FileReader over Blobs (and ArrayBuffers): results arrive
    // asynchronously with load/loadend events, as in browsers.
    global.FileReader = function () { this.result = null; this.error = null; this.readyState = 0; this.onload = this.onloadend = this.onerror = null; };
    global.FileReader.EMPTY = 0; global.FileReader.LOADING = 1; global.FileReader.DONE = 2;
    global.FileReader.prototype._read = function (blob, convert) {
        var self = this;
        this.readyState = 1;
        global.setTimeout(function () {
            var buf = blob instanceof ArrayBuffer ? blob : blob && blob._buf ? blob._buf : blob && blob.buffer ? blob.buffer : new ArrayBuffer(0);
            self.result = convert(buf, blob && blob.type || '');
            self.readyState = 2;
            var ev = { target: self, type: 'load' };
            if (self.onload) self.onload(ev);
            if (self.dispatchEvent) self.dispatchEvent(new Event('load'));
            if (self.onloadend) self.onloadend({ target: self, type: 'loadend' });
        }, 0);
    };
    global.FileReader.prototype.readAsArrayBuffer = function (b) { this._read(b, function (buf) { return buf.slice(0); }); };
    global.FileReader.prototype.readAsText = function (b) { this._read(b, function (buf) { return new TextDecoder().decode(new Uint8Array(buf)); }); };
    global.FileReader.prototype.readAsBinaryString = function (b) { this._read(b, function (buf) { var u = new Uint8Array(buf), s = ''; for (var i = 0; i < u.length; i += 8192) s += String.fromCharCode.apply(null, u.subarray(i, i + 8192)); return s; }); };
    global.FileReader.prototype.readAsDataURL = function (b) { this._read(b, function (buf, type) { return 'data:' + (type || 'application/octet-stream') + ';base64,' + global.__base64(new Uint8Array(buf)); }); };
    global.FileReader.prototype.abort = function () { this.readyState = 2; };
    global.FileReader.prototype.addEventListener = function (t, f) { this['on' + t] = f; };
    global.URL = global.webkitURL = {
        createObjectURL: function (b) { var k = 'blob:crysirror/' + (nextBlob++); blobs[k] = b; return k; },
        revokeObjectURL: function (k) { delete blobs[k]; }
    };
    function Image(w, h) {
        Element.call(this, 'img');
        this._src = '';
        this.width = w || 0; this.height = h || 0; this.naturalWidth = 0; this.naturalHeight = 0;
        this.complete = false;
        this.crossOrigin = null;
    }
    Image.prototype = Object.create(Element.prototype);
    Object.defineProperty(Image.prototype, 'src', {
        get: function () { return this._src; },
        set: function (v) {
            var self = this;
            this._src = v;
            this.complete = false;
            global.setTimeout(function () {
                var r = null;
                if (String(v).indexOf('blob:') === 0) { var b = blobs[v]; r = b ? cs('image', b._buf) : null; }
                else if (String(v).indexOf('data:') === 0) { r = cs('image', __dataUrl(v)); }
                else r = cs('image', v);
                if (!r) { cs('log', 2, 'image not found: ' + v); self.dispatchEvent(new Event('error')); return; }
                self._csImage = r[0]; self.width = self.naturalWidth = r[1]; self.height = self.naturalHeight = r[2];
                self.complete = true;
                self.dispatchEvent(new Event('load'));
            }, 0);
        }
    });
    Image.prototype.decode = function () { return Promise.resolve(); };
    global.Image = global.HTMLImageElement = Image;
    // `new Option(text, value, defaultSelected, selected)`: an <option> element.
    function Option(text, value, defaultSelected, selected) {
        Element.call(this, 'option');
        this.text = this.textContent = text === undefined ? '' : String(text);
        this.value = value === undefined ? this.text : String(value);
        this.defaultSelected = !!defaultSelected;
        this.selected = !!selected;
    }
    Option.prototype = Object.create(Element.prototype);
    global.Option = global.HTMLOptionElement = Option;
    global.__dataUrl = function (url) {
        var m = /^data:[^;,]*(;base64)?,(.*)$/.exec(url);
        if (!m) return new ArrayBuffer(0);
        var bin = m[1] ? atob(m[2]) : decodeURIComponent(m[2]);
        var u = new Uint8Array(bin.length);
        for (var i = 0; i < bin.length; i++) u[i] = bin.charCodeAt(i) & 255;
        return u.buffer;
    };
    var B64 = 'ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/';
    global.btoa = function (s) {
        var out = '', i = 0;
        while (i < s.length) {
            var a = s.charCodeAt(i++), b = s.charCodeAt(i++), c = s.charCodeAt(i++);
            var n = (a << 16) | ((b || 0) << 8) | (c || 0);
            out += B64[(n >> 18) & 63] + B64[(n >> 12) & 63] + (isNaN(b) ? '=' : B64[(n >> 6) & 63]) + (isNaN(c) ? '=' : B64[n & 63]);
        }
        return out;
    };
    global.atob = function (s) {
        s = String(s).replace(/[^A-Za-z0-9+/]/g, '');
        var out = '', buf = 0, bits = 0;
        for (var i = 0; i < s.length; i++) {
            buf = (buf << 6) | B64.indexOf(s[i]); bits += 6;
            if (bits >= 8) { bits -= 8; out += String.fromCharCode((buf >> bits) & 255); }
        }
        return out;
    };

    // ---- media elements ------------------------------------------------------
    function Audio(src) {
        Element.call(this, 'audio');
        this.volume = 1; this.loop = false; this.currentTime = 0; this.paused = true; this.duration = 0; this.readyState = 0;
        if (src) this.src = src;
    }
    Audio.prototype = Object.create(Element.prototype);
    Audio.prototype.canPlayType = function (t) { return /ogg|wav|mp4|m4a|aac|mpeg/.test(t) ? 'probably' : ''; };
    Audio.prototype.play = function () { this.paused = false; return Promise.resolve(); };
    Audio.prototype.pause = function () { this.paused = true; };
    Audio.prototype.load = function () {};
    global.Audio = global.HTMLAudioElement = Audio;
    // Video elements: the source's header (`videoProbe`) gives the picture
    // size and duration; playback runs on the host media service (`media`),
    // and drawing the element (a kind 6 record) shows its current picture.
    // currentTime follows the page clock. Visible <video> children of the
    // body are composited over the canvas by `__videoOverlay`.
    var nextVideo = 1;
    function HTMLVideoElement() {
        Element.call(this, 'video');
        this._csVideo = nextVideo++;
        this._src = ''; this._base = 0; this._t0 = 0; this._timer = 0; this._started = false; this._playWhenReady = false;
        this._volume = 1; this._muted = false; this._loop = false;
        this.paused = true; this.ended = false; this.autoplay = false; this.preload = 'auto';
        this._rate = 1; this._preservesPitch = true; this.defaultPlaybackRate = 1;
        this.readyState = 0; this.networkState = 0; this.videoWidth = 0; this.videoHeight = 0; this.duration = NaN; this.error = null;
    }
    HTMLVideoElement.prototype = Object.create(Element.prototype);
    var VP = HTMLVideoElement.prototype;
    // The shared decoders: VP8 WebM, H.264/H.265/AV1 MP4.
    VP.canPlayType = function (type) {
        var m = /^\s*video\/(webm|mp4)\s*(?:;\s*codecs\s*=\s*"?([^"]*)"?)?/i.exec(String(type));
        if (!m) return '';
        if (!m[2]) return 'maybe';
        var ok = m[1].toLowerCase() === 'webm' ? /^(vp8|vorbis|opus)$/i : /^(avc1[.\w]*|hev1[.\w]*|hvc1[.\w]*|av01[.\w]*|mp4a[.\w]*)$/i;
        return m[2].split(',').every(function (c) { return ok.test(c.trim()); }) ? 'probably' : '';
    };
    // Media events are queued tasks, as in browsers: handlers attached after
    // load() or play() still see them.
    VP._fire = function (type) { var self = this; global.setTimeout(function () { self.dispatchEvent(new Event(type)); }, 0); };
    VP._gain = function () { return this._muted ? 0 : this._volume; };
    VP._now = function () { return performance.now() / 1000; };
    Object.defineProperty(VP, 'src', {
        get: function () { return this._src; },
        set: function (v) {
            v = v == null ? '' : String(v);
            this._stop();
            this._src = v; this.readyState = 0; this.videoWidth = 0; this.videoHeight = 0; this.duration = NaN; this.error = null; this._base = 0; this.ended = false;
            // A browser starts loading a new source by itself.
            if (v) { var self = this; global.setTimeout(function () { if (self._src === v && self.readyState === 0) self.load(); }, 0); }
        }
    });
    // Chromium's playback rates: 0 (the clock holds) or 1/16..16, else a
    // NotSupportedError. A change re-anchors the clock at the current time.
    Object.defineProperty(VP, 'playbackRate', {
        get: function () { return this._rate; },
        set: function (v) {
            v = +v;
            if (!isFinite(v)) throw new TypeError("Failed to set the 'playbackRate' property on 'HTMLMediaElement': The provided double value is non-finite.");
            if (v !== 0 && (v < 0.0625 || v > 16)) { var e = new Error('The provided playback rate (' + v + ') is not in the supported playback range.'); e.name = 'NotSupportedError'; throw e; }
            if (v === this._rate) return;
            if (!this.paused) { this._base = this.currentTime; this._t0 = this._now(); }
            this._rate = v;
            this._sendRate(true);
            this._schedule();
            this._fire('ratechange');
        }
    });
    ['preservesPitch', 'webkitPreservesPitch', 'mozPreservesPitch'].forEach(function (name) {
        Object.defineProperty(VP, name, {
            get: function () { return this._preservesPitch; },
            set: function (v) { v = !!v; if (v === this._preservesPitch) return; this._preservesPitch = v; if (this._rate !== 1) this._sendRate(true); }
        });
    });
    VP._sendRate = function (changed) { if (this._started && (changed || this._rate !== 1)) cs('media', 'rate', this._csVideo, this._rate, this._preservesPitch); };
    Object.defineProperty(VP, 'currentSrc', { get: function () { return this._src; } });
    Object.defineProperty(VP, 'volume', { get: function () { return this._volume; }, set: function (v) { this._volume = Math.max(0, Math.min(1, +v)); if (this._started) cs('media', 'gain', this._csVideo, this._gain()); } });
    Object.defineProperty(VP, 'muted', { get: function () { return this._muted; }, set: function (v) { this._muted = !!v; if (this._started) cs('media', 'gain', this._csVideo, this._gain()); } });
    Object.defineProperty(VP, 'loop', {
        get: function () { return this._loop; },
        set: function (v) {
            v = !!v;
            if (v === this._loop) return;
            this._loop = v;
            // The host stream loops as started: restart it at the current time.
            if (this._started) { var t = this.currentTime; cs('media', 'play', this._csVideo, this._src, v, this._gain(), t); this._sendRate(false); if (this.paused) cs('media', 'pause', this._csVideo); this._schedule(); }
        }
    });
    Object.defineProperty(VP, 'currentTime', {
        get: function () {
            if (this.paused) return this._base;
            var t = this._base + (this._now() - this._t0) * this._rate;
            var d = this.duration;
            if (d > 0 && isFinite(d)) t = this._loop ? t % d : Math.min(d, t);
            return t;
        },
        set: function (v) {
            v = Math.max(0, +v || 0);
            this._base = v; this._t0 = this._now(); this.ended = false;
            if (this._started) cs('media', 'seek', this._csVideo, v);
            this._fire('seeked');
            this._schedule();
        }
    });
    VP.load = function () {
        var src = this._src;
        if (!src) return;
        var r = cs('videoProbe', this._csVideo, src);
        if (typeof r === 'string') {
            this.error = { code: 4, message: r };
            cs('log', 3, 'video ' + src + ': ' + r);
            this._fire('error');
            return;
        }
        this.videoWidth = r[0]; this.videoHeight = r[1]; this.duration = r[2] > 0 ? r[2] : Infinity;
        this.readyState = 4;
        // The load algorithm resets the rate to the default rate.
        if (this._rate !== this.defaultPlaybackRate) { this._rate = this.defaultPlaybackRate; this._fire('ratechange'); }
        ['loadstart', 'durationchange', 'loadedmetadata', 'loadeddata', 'canplay', 'canplaythrough'].forEach(this._fire, this);
        if (this.autoplay || this._playWhenReady) { var self = this; global.setTimeout(function () { self.play(); }, 0); }
    };
    VP.play = function () {
        if (this.readyState < 4) { this._playWhenReady = true; return Promise.resolve(); }
        this._playWhenReady = false;
        if (!this.paused) return Promise.resolve();
        if (this.ended) { this._base = 0; this.ended = false; }
        this.paused = false; this._t0 = this._now();
        if (!this._started) { this._started = true; cs('media', 'play', this._csVideo, this._src, this._loop, this._gain(), this._base); this._sendRate(false); }
        else cs('media', 'resume', this._csVideo);
        this._schedule();
        this._fire('play'); this._fire('playing');
        return Promise.resolve();
    };
    VP.pause = function () {
        this._playWhenReady = false;
        if (this.paused) return;
        this._base = this.currentTime; this.paused = true;
        if (this._timer) { global.clearTimeout(this._timer); this._timer = 0; }
        if (this._started) cs('media', 'pause', this._csVideo);
        this._fire('pause');
    };
    // The 'ended' event at the end of a non-looping stream.
    VP._schedule = function () {
        if (this._timer) { global.clearTimeout(this._timer); this._timer = 0; }
        var d = this.duration;
        if (this.paused || this._loop || !(this._rate > 0) || !(d > 0 && isFinite(d))) return;
        var self = this;
        this._timer = global.setTimeout(function () {
            self._timer = 0;
            self._base = d; self.paused = true; self.ended = true;
            self._fire('pause'); self._fire('ended');
        }, Math.max(0, d - this.currentTime) * 1000 / this._rate);
    };
    VP._stop = function () {
        if (this._timer) { global.clearTimeout(this._timer); this._timer = 0; }
        if (this._started) cs('media', 'remove', this._csVideo);
        this._started = false; this.paused = true; this._playWhenReady = false;
    };
    VP._csFrame = function () { return this.readyState >= 4 ? [6, this._csVideo, this.videoWidth, this.videoHeight] : null; };
    global.HTMLVideoElement = HTMLVideoElement;
    // The page layer over a game canvas: a canvas whose style opacity is 0
    // (RPG Maker's hideScreen while a movie plays) shows nothing, and the
    // playing <video> children of the body become records (kind 6). Both
    // cores centre the video over the canvas; its box is its CSS size (else
    // its width/height attributes, else the canvas's) in the canvas's CSS
    // scale, and its picture is letterboxed in the box (object-fit: contain,
    // the default). Bars show what is beneath (the page background).
    function cssPx(v) { var m = /^\s*([\d.]+)\s*(px)?\s*$/.exec(v == null ? '' : String(v)); return m ? +m[1] : 0; }
    global.__videoOverlay = function (recs, canvas, keyOf) {
        var w = canvas.width, h = canvas.height;
        var cop = canvas.style.opacity;
        if (cop !== '' && cop !== undefined && cop !== null && !(+cop > 0)) recs.length = 0;
        var cw = cssPx(canvas.style.width) || w, ch = cssPx(canvas.style.height) || h;
        document.body.children.forEach(function (v) {
            if (!(v instanceof HTMLVideoElement) || v.readyState < 4 || !v._started || v.style.display === 'none' || v.style.visibility === 'hidden') return;
            var op = v.style.opacity === '' || v.style.opacity === undefined ? 1 : +v.style.opacity;
            if (!(op > 0)) return;
            var bw = (cssPx(v.style.width) || +v.width || cw) * w / cw, bh = (cssPx(v.style.height) || +v.height || ch) * h / ch;
            var k = Math.min(bw / v.videoWidth, bh / v.videoHeight);
            var dw = v.videoWidth * k, dh = v.videoHeight * k;
            recs.push(6, v._csVideo, 0, 0, v.videoWidth, v.videoHeight, k, 0, 0, k, (w - dw) / 2, (h - dh) / 2, Math.min(1, op), 0, 0xffffff, -1,
                0, 0, -1, -1, 0, keyOf(v), -1, -1, 0);
        });
    };

    // ---- requests --------------------------------------------------------------
    function XMLHttpRequest() {
        EventTargetMixin(this);
        this.readyState = 0; this.status = 0; this.responseType = ''; this.response = null; this.responseText = '';
    }
    XMLHttpRequest.prototype.open = function (method, url, async) { this._url = url; this._async = async !== false; this.readyState = 1; };
    XMLHttpRequest.prototype.overrideMimeType = function () {};
    XMLHttpRequest.prototype.setRequestHeader = function () {};
    XMLHttpRequest.prototype.getResponseHeader = function () { return null; };
    XMLHttpRequest.prototype.getAllResponseHeaders = function () { return ''; };
    XMLHttpRequest.prototype.abort = function () {};
    XMLHttpRequest.prototype.send = function () {
        var self = this;
        function finish() {
            var bin = self.responseType === 'arraybuffer' || self.responseType === 'blob';
            var data = String(self._url).indexOf('data:') === 0 ? __dataUrl(self._url) : cs('read', self._url, bin ? 'bytes' : 'text');
            self.readyState = 4;
            if (data === null) {
                self.status = 404;
                self.dispatchEvent(new Event('readystatechange'));
                self.dispatchEvent(new Event('error'));
                self.dispatchEvent(new Event('loadend'));
                return;
            }
            self.status = 200;
            if (self.responseType === 'json') { try { self.response = JSON.parse(data); } catch (e) { self.response = null; } }
            else if (self.responseType === 'blob') { self.response = new Blob([data]); }
            else { self.response = data; if (!bin) self.responseText = data; }
            self.dispatchEvent(new Event('readystatechange'));
            self.dispatchEvent(new Event('load'));
            self.dispatchEvent(new Event('loadend'));
        }
        if (this._async) global.setTimeout(finish, 0); else finish();
    };
    global.XMLHttpRequest = XMLHttpRequest;
    global.fetch = function (url) {
        return new Promise(function (resolve, reject) {
            global.setTimeout(function () {
                var bytes = cs('read', url, 'bytes');
                if (bytes === null) { resolve({ ok: false, status: 404, json: function () { return Promise.reject(new Error('404')); }, text: function () { return Promise.resolve(''); }, arrayBuffer: function () { return Promise.resolve(new ArrayBuffer(0)); } }); return; }
                var text = function () { return cs('read', url, 'text'); };
                resolve({ ok: true, status: 200, url: url, arrayBuffer: function () { return Promise.resolve(bytes); }, text: function () { return Promise.resolve(text()); }, json: function () { return Promise.resolve(JSON.parse(text())); }, blob: function () { return Promise.resolve(new Blob([bytes])); } });
            }, 0);
        });
    };

    // ---- storage --------------------------------------------------------------
    var keys = {};
    global.localStorage = {
        getItem: function (k) { var v = cs('storageGet', k); if (v !== null) keys[k] = 1; return v; },
        setItem: function (k, v) { keys[k] = 1; cs('storageSet', k, String(v)); },
        removeItem: function (k) { delete keys[k]; cs('storageRemove', k); },
        clear: function () {},
        key: function (i) { return Object.keys(keys)[i] || null; },
        get length() { return Object.keys(keys).length; }
    };
    global.sessionStorage = { getItem: function () { return null; }, setItem: function () {}, removeItem: function () {} };
    // IndexedDB is not provided: opening a database fails asynchronously,
    // so storage libraries fall back to localStorage (desktop MV/MZ saves go
    // through the NW.js file system instead).
    function IDBRequest() { EventTargetMixin(this); this.result = null; this.error = null; this.readyState = 'pending'; }
    global.indexedDB = {
        open: function (name) {
            var r = new IDBRequest();
            global.setTimeout(function () {
                r.readyState = 'done';
                r.error = { name: 'NotSupportedError', message: 'IndexedDB is not available' };
                r.dispatchEvent(new Event('error'));
            }, 0);
            return r;
        },
        deleteDatabase: function () { return global.indexedDB.open(); },
        cmp: function (a, b) { return a < b ? -1 : a > b ? 1 : 0; }
    };

    // ---- environment ----------------------------------------------------------
    global.navigator = {
        userAgent: 'Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/96.0 Safari/537.36 CrySirror',
        platform: 'Win32', language: 'ja-JP', languages: ['ja-JP', 'en-US'], maxTouchPoints: 0, onLine: true, standalone: false, vendor: 'CrySirror',
        getGamepads: function () { return []; }, vibrate: function () {}, hardwareConcurrency: 4,
        serviceWorker: undefined
    };
    global.location = { href: 'file:///index.html', protocol: 'file:', host: '', hostname: '', pathname: '/index.html', search: '', hash: '', origin: 'file://', reload: function () { cs('log', 2, 'location.reload ignored'); } };
    global.history = { pushState: function () {}, replaceState: function () {} };
    global.screen = { width: 1920, height: 1080, availWidth: 1920, availHeight: 1080, orientation: { type: 'landscape-primary', angle: 0 } };
    global.devicePixelRatio = 1;
    // The window's client area is the project's screen size; moving or
    // resizing the window changes only these values (the host owns the window).
    var screenSize = cs('screenSize');
    global.innerWidth = global.outerWidth = screenSize[0]; global.innerHeight = global.outerHeight = screenSize[1];
    global.screenX = global.screenLeft = 0; global.screenY = global.screenTop = 0;
    global.moveTo = function (x, y) { global.screenX = global.screenLeft = +x || 0; global.screenY = global.screenTop = +y || 0; };
    global.moveBy = function (dx, dy) { global.moveTo(global.screenX + (+dx || 0), global.screenY + (+dy || 0)); };
    global.resizeTo = function (w, h) {
        global.innerWidth = global.outerWidth = Math.max(1, Math.floor(+w || 0)); global.innerHeight = global.outerHeight = Math.max(1, Math.floor(+h || 0));
        global.dispatchEvent(new Event('resize'));
    };
    global.resizeBy = function (dw, dh) { global.resizeTo(global.innerWidth + (+dw || 0), global.innerHeight + (+dh || 0)); };
    global.scrollX = 0; global.scrollY = 0; global.pageXOffset = 0; global.pageYOffset = 0;
    global.getComputedStyle = function () { return { getPropertyValue: function () { return ''; } }; };
    global.matchMedia = function () { return { matches: false, addListener: function () {}, removeListener: function () {}, addEventListener: function () {} }; };
    global.scrollTo = function () {};
    global.focus = function () {};
    global.close = function () { __closed = true; };
    global.open = function () { return null; };
    global.nw = undefined;
    global.TextEncoder = function () {};
    global.TextEncoder.prototype.encode = function (s) { s = unescape(encodeURIComponent(String(s))); var u = new Uint8Array(s.length); for (var i = 0; i < s.length; i++) u[i] = s.charCodeAt(i); return u; };
    global.TextDecoder = function () {};
    global.TextDecoder.prototype.decode = function (u) { if (!u) return ''; u = u instanceof ArrayBuffer ? new Uint8Array(u) : u; var s = ''; for (var i = 0; i < u.length; i++) s += String.fromCharCode(u[i]); try { return decodeURIComponent(escape(s)); } catch (e) { return s; } };
    global.WebAssembly = undefined;
    global.Worker = undefined;
    global.MutationObserver = function () { this.observe = function () {}; this.disconnect = function () {}; };
    global.ResizeObserver = global.MutationObserver;
    global.IntersectionObserver = global.MutationObserver;

    // ---- input --------------------------------------------------------------------
    var KEYS = [ // [bit index, keyCode, key]
        [0, 13, 'Enter'], [1, 32, ' '], [2, 37, 'ArrowLeft'], [3, 39, 'ArrowRight'], [4, 38, 'ArrowUp'], [5, 40, 'ArrowDown'], [6, 9, 'Tab'],
        [7, 87, 'w'], [8, 65, 'a'], [9, 83, 's'], [10, 68, 'd'], [11, 16, 'Shift'], [12, 17, 'Control'], [13, 69, 'e'], [14, 81, 'q'], [15, 70, 'f'],
        [18, 82, 'r'], [19, 27, 'Escape'], [20, 8, 'Backspace'], [21, 36, 'Home'], [22, 35, 'End'], [23, 33, 'PageUp'], [24, 34, 'PageDown'],
        [25, 48, '0'], [26, 49, '1'], [27, 50, '2'], [28, 51, '3'], [29, 52, '4'], [30, 53, '5'], [31, 54, '6'], [32, 55, '7'], [33, 56, '8'], [34, 57, '9'],
        [35, 112, 'F1'], [36, 113, 'F2'], [37, 114, 'F3'], [38, 115, 'F4'], [39, 116, 'F5'], [40, 117, 'F6'], [41, 118, 'F7'], [42, 119, 'F8'], [43, 120, 'F9'], [44, 121, 'F10'], [45, 122, 'F11'], [46, 123, 'F12'],
        [49, 67, 'c'], [50, 76, 'l'], [52, 90, 'z'], [53, 45, 'Insert'], [54, 18, 'Alt'], [55, 46, 'Delete'], [56, 72, 'h'], [57, 73, 'i'], [58, 74, 'j'], [59, 77, 'm'], [60, 86, 'v'], [61, 84, 't'], [62, 66, 'b'], [63, 78, 'n']
    ];
    var prevDown = [0, 0], prevMouse = false, mouse = [0, 0], pendingUp = [];
    function bit(lo, hi, i) { return i < 32 ? (lo >>> i) & 1 : (hi >>> (i - 32)) & 1; }
    function keyEvent(type, k) {
        var ev = new Event(type, { keyCode: k[1], which: k[1], key: k[2], code: k[2], repeat: false, ctrlKey: false, shiftKey: false, altKey: false, metaKey: false });
        global.dispatchEvent(ev);
        document.dispatchEvent(ev);
    }
    function canvasAt(x, y) {
        var found = null;
        (function walk(e) {
            for (var i = 0; i < e.children.length; i++) {
                var c = e.children[i];
                if (c.tagName === 'CANVAS' && x >= 0 && y >= 0 && x < c.width && y < c.height) found = c;
                walk(c);
            }
        })(document.body);
        return found;
    }
    function pollInput() {
        var s = cs('input');
        var lo = s[0], hi = s[1], plo = s[2], phi = s[3];
        // A key pressed and released between two frames is held for one
        // frame, since the engine polls key state once per update.
        var ups = pendingUp; pendingUp = [];
        ups.forEach(function (k) { if (!bit(lo, hi, k[0])) keyEvent('keyup', k); });
        for (var i = 0; i < KEYS.length; i++) {
            var k = KEYS[i];
            var now = bit(lo, hi, k[0]), was = bit(prevDown[0], prevDown[1], k[0]), edge = bit(plo, phi, k[0]);
            if ((now && !was) || (edge && !was)) keyEvent('keydown', k);
            if (!now && was) keyEvent('keyup', k);
            else if (edge && !now && !was) pendingUp.push(k);
        }
        prevDown = [lo, hi];
        var m = bit(lo, hi, 16) || bit(plo, phi, 16);
        var x = s[4], y = s[5];
        // Mouse events target the topmost canvas under the pointer (page
        // elements have no layout beyond a canvas's own size at the origin)
        // and bubble to the document and window unless propagation stops.
        var mouseEv = function (type) {
            var target = canvasAt(x, y);
            var ev = new Event(type, { pageX: x, pageY: y, clientX: x, clientY: y, screenX: x, screenY: y, offsetX: x, offsetY: y,
                button: 0, which: 1, buttons: m ? 1 : 0, layerX: x, layerY: y, bubbles: true });
            if (target) target.dispatchEvent(ev);
            if (!ev.cancelBubble) document.dispatchEvent(ev);
            if (!ev.cancelBubble) global.dispatchEvent(ev);
        };
        if (x !== mouse[0] || y !== mouse[1]) mouseEv('mousemove');
        if (m && !prevMouse) mouseEv('mousedown');
        if (!m && prevMouse) mouseEv('mouseup');
        if (bit(plo, phi, 16) && prevMouse === false && !bit(lo, hi, 16)) mouseEv('mouseup');
        prevMouse = !!bit(lo, hi, 16);
        mouse = [x, y];
    }

    // ---- main loop ------------------------------------------------------------
    var __closed = false;
    global.__crysirror_frame_presented = false;
    // DOMContentLoaded now; load after the work already queued by the page
    // scripts (script load events, local requests), as resources finish first.
    global.__crysirror_start = function () {
        document.readyState = 'interactive';
        document.dispatchEvent(new Event('DOMContentLoaded'));
        global.setTimeout(function () {
            document.readyState = 'complete';
            document.dispatchEvent(new Event('readystatechange'));
            global.dispatchEvent(new Event('load'));
        }, 0);
    };
    global.__crysirror_loop = function () {
        if (__closed) throw new Error('session closed');
        pollInput();
        var due = timers.filter(function (t) { return t.at <= frameTime; });
        for (var i = 0; i < due.length; i++) {
            var t = due[i];
            if (t.every) t.at = frameTime + t.every; else global.clearTimeout(t.id);
            try { if (typeof t.fn === 'function') t.fn.apply(null, t.args); else (0, eval)(String(t.fn)); } catch (e) { __report(e, 'timer ' + String(t.fn).slice(0, 160)); }
        }
        // Zero-delay timers queued by the callbacks above run in this frame too.
        for (var guard = 0; guard < 8; guard++) {
            var more = timers.filter(function (t) { return t.at <= frameTime && !t.every; });
            if (!more.length) break;
            more.forEach(function (t) { global.clearTimeout(t.id); try { t.fn.apply(null, t.args); } catch (e) { __report(e, 'timer ' + String(t.fn).slice(0, 160)); } });
        }
        var q = rafQueue; rafQueue = [];
        global.__crysirror_frame_presented = false;
        for (var j = 0; j < q.length; j++) { try { q[j].cb(frameTime); } catch (e) { __report(e, 'animation frame'); } }
        if (!global.__crysirror_frame_presented) cs('tick');
        frameTime += 1000 / 60;
    };
})(this);
