// SPDX-License-Identifier: MPL-2.0
// The NW.js environment of desktop RPG Maker MV/MZ games: `require` for the
// Node modules the core scripts and plugins use (fs, path, os, nw.gui),
// `process`, `nw` and `Buffer`. The game folder is `/game`; files resolve
// through the native overlay (save root over the read-only game folder).
(function (global) {
    'use strict';
    var cs = __cs;
    var ROOT = '/game';
    var appRoot = cs('root');
    var mainFile = ROOT + (appRoot ? '/' + appRoot : '') + '/index.html';

    // ---- Buffer ---------------------------------------------------------------
    function utf8(s) { return new TextEncoder().encode(String(s)); }
    class Buffer extends Uint8Array {
        static from(v, enc, len) {
            if (typeof v === 'string') {
                enc = (enc || 'utf8').toLowerCase();
                if (enc === 'base64') { var bin = atob(v); var b = Buffer.alloc(bin.length); for (var i = 0; i < bin.length; i++) b[i] = bin.charCodeAt(i) & 255; return b; }
                if (enc === 'hex') { var h = Buffer.alloc(v.length >> 1); for (var j = 0; j < h.length; j++) h[j] = parseInt(v.substr(j * 2, 2), 16); return h; }
                if (enc === 'latin1' || enc === 'binary' || enc === 'ascii') { var l = Buffer.alloc(v.length); for (var k = 0; k < v.length; k++) l[k] = v.charCodeAt(k) & 255; return l; }
                var u = utf8(v), out = Buffer.alloc(u.length); out.set(u); return out;
            }
            if (v instanceof ArrayBuffer) return new Buffer(v, enc || 0, len === undefined ? v.byteLength - (enc || 0) : len);
            if (ArrayBuffer.isView(v)) { var c = Buffer.alloc(v.byteLength); c.set(new Uint8Array(v.buffer, v.byteOffset, v.byteLength)); return c; }
            if (Array.isArray(v)) { var a = Buffer.alloc(v.length); a.set(v); return a; }
            if (v && v.type === 'Buffer' && Array.isArray(v.data)) return Buffer.from(v.data);
            throw new TypeError('Buffer.from: unsupported source');
        }
        static alloc(n, fill) { var b = new Buffer(n); if (fill !== undefined) b.fill(typeof fill === 'string' ? fill.charCodeAt(0) : fill); return b; }
        static allocUnsafe(n) { return new Buffer(n); }
        static isBuffer(b) { return b instanceof Buffer; }
        static byteLength(s, enc) { return typeof s === 'string' ? Buffer.from(s, enc).length : s.byteLength; }
        static concat(list, total) {
            if (total === undefined) total = list.reduce(function (n, b) { return n + b.length; }, 0);
            var out = Buffer.alloc(total), o = 0;
            list.forEach(function (b) { out.set(b.subarray(0, Math.min(b.length, total - o)), o); o += b.length; });
            return out;
        }
        toString(enc, start, end) {
            var v = this.subarray(start || 0, end === undefined ? this.length : end);
            enc = (enc || 'utf8').toLowerCase();
            if (enc === 'base64') return __base64(v);
            if (enc === 'hex') return Array.prototype.map.call(v, function (x) { return (x < 16 ? '0' : '') + x.toString(16); }).join('');
            if (enc === 'latin1' || enc === 'binary' || enc === 'ascii') { var s = ''; for (var i = 0; i < v.length; i++) s += String.fromCharCode(v[i]); return s; }
            return new TextDecoder().decode(v);
        }
        toJSON() { return { type: 'Buffer', data: Array.prototype.slice.call(this) }; }
        equals(o) { if (o.length !== this.length) return false; for (var i = 0; i < this.length; i++) if (o[i] !== this[i]) return false; return true; }
        write(str, offset) { var b = Buffer.from(str); this.set(b.subarray(0, this.length - (offset || 0)), offset || 0); return Math.min(b.length, this.length - (offset || 0)); }
        slice(a, b) { var s = this.subarray(a, b); return new Buffer(s.buffer, s.byteOffset, s.length); }
        readUInt8(o) { return this[o]; }
        readUInt16LE(o) { return this[o] | (this[o + 1] << 8); }
        readUInt32LE(o) { return (this[o] | (this[o + 1] << 8) | (this[o + 2] << 16)) + this[o + 3] * 0x1000000; }
        readInt32LE(o) { return this[o] | (this[o + 1] << 8) | (this[o + 2] << 16) | (this[o + 3] << 24); }
        writeUInt8(v, o) { this[o] = v; return o + 1; }
        writeUInt32LE(v, o) { this[o] = v; this[o + 1] = v >>> 8; this[o + 2] = v >>> 16; this[o + 3] = v >>> 24; return o + 4; }
    }
    global.Buffer = Buffer;

    // ---- path -------------------------------------------------------------------
    function normalizeParts(p) {
        var abs = /^[\/\\]/.test(p) || /^[A-Za-z]:/.test(p), out = [];
        String(p).replace(/^[A-Za-z]:/, '').split(/[\/\\]+/).forEach(function (s) {
            if (!s || s === '.') return;
            if (s === '..') { if (out.length && out[out.length - 1] !== '..') out.pop(); else if (!abs) out.push('..'); return; }
            out.push(s);
        });
        return { abs: abs, parts: out };
    }
    var path = {
        sep: '/', delimiter: ';',
        normalize: function (p) { var n = normalizeParts(p); var s = (n.abs ? '/' : '') + n.parts.join('/'); return s || (n.abs ? '/' : '.'); },
        join: function () { var a = Array.prototype.filter.call(arguments, function (x) { return x !== ''; }).map(String); var j = path.normalize(a.join('/')); return /[\/\\]$/.test(a[a.length - 1] || '') && j !== '/' ? j + '/' : j; },
        resolve: function () {
            var r = '';
            for (var i = arguments.length - 1; i >= -1; i--) {
                var p = i >= 0 ? String(arguments[i]) : process.cwd();
                if (!p) continue;
                r = p + (r ? '/' + r : '');
                if (/^[\/\\]/.test(p) || /^[A-Za-z]:/.test(p)) break;
            }
            var n = path.normalize(r);
            return n.length > 1 ? n.replace(/\/$/, '') : n;
        },
        dirname: function (p) { p = String(p).replace(/[\/\\]+$/, ''); var i = Math.max(p.lastIndexOf('/'), p.lastIndexOf('\\')); return i < 0 ? '.' : i === 0 ? '/' : p.slice(0, i); },
        basename: function (p, ext) { var b = String(p).replace(/[\/\\]+$/, '').split(/[\/\\]/).pop(); return ext && b.slice(-ext.length) === ext ? b.slice(0, -ext.length) : b; },
        extname: function (p) { var b = path.basename(p), i = b.lastIndexOf('.'); return i <= 0 ? '' : b.slice(i); },
        isAbsolute: function (p) { return /^[\/\\]/.test(p) || /^[A-Za-z]:/.test(p); },
        relative: function (from, to) {
            var a = normalizeParts(path.resolve(from)).parts, b = normalizeParts(path.resolve(to)).parts, i = 0;
            while (i < a.length && i < b.length && a[i] === b[i]) i++;
            return a.slice(i).map(function () { return '..'; }).concat(b.slice(i)).join('/');
        },
        parse: function (p) { var base = path.basename(p), ext = path.extname(p); return { root: path.isAbsolute(p) ? '/' : '', dir: path.dirname(p), base: base, ext: ext, name: ext ? base.slice(0, -ext.length) : base }; },
        format: function (o) { return (o.dir ? o.dir + '/' : o.root || '') + (o.base || (o.name || '') + (o.ext || '')); }
    };
    path.posix = path; path.win32 = path;

    // ---- fs ---------------------------------------------------------------------
    function fsError(code, op, p) {
        var messages = { ENOENT: 'no such file or directory', EEXIST: 'file already exists', EISDIR: 'illegal operation on a directory', ENOTDIR: 'not a directory', ENOTEMPTY: 'directory not empty', EACCES: 'permission denied' };
        var e = new Error(code + ': ' + (messages[code] || 'i/o error') + ', ' + op + " '" + p + "'");
        e.code = code; e.errno = -1; e.syscall = op; e.path = p;
        return e;
    }
    // Game-relative path, or null outside the game folder.
    function rel(p) {
        if (typeof p !== 'string') p = String(p && p.href ? p.href.replace(/^file:\/\//, '') : p);
        var abs = path.resolve(p);
        if (abs === ROOT) return '';
        return abs.indexOf(ROOT + '/') === 0 ? abs.slice(ROOT.length + 1) : null;
    }
    function call(op, p, a, b) {
        var r = rel(p);
        if (r === null) throw fsError('EACCES', op, p);
        var e = cs('fs', op, r, a, b);
        if (typeof e === 'string') throw fsError(e, op, p);
        return e;
    }
    function Stats(st) {
        var dir = st[0], now = new Date();
        this.size = st[1]; this.mode = dir ? 0o40755 : 0o100644; this.mtime = this.ctime = this.atime = this.birthtime = now; this.mtimeMs = now.getTime();
        this.isDirectory = function () { return dir; }; this.isFile = function () { return !dir; }; this.isSymbolicLink = function () { return false; };
    }
    function data(v, enc) {
        if (typeof v === 'string') return Buffer.from(v, typeof enc === 'string' ? enc : enc && enc.encoding).buffer;
        if (v instanceof ArrayBuffer) return v;
        if (ArrayBuffer.isView(v)) return v.buffer.slice(v.byteOffset, v.byteOffset + v.byteLength);
        return Buffer.from(String(v)).buffer;
    }
    var fs = {
        constants: { F_OK: 0, R_OK: 4, W_OK: 2, X_OK: 1 },
        existsSync: function (p) { var r = rel(p); return r !== null && cs('fs', 'stat', r) !== null; },
        statSync: function (p, o) { var r = rel(p); var st = r === null ? null : cs('fs', 'stat', r); if (!st) { if (o && o.throwIfNoEntry === false) return undefined; throw fsError('ENOENT', 'stat', p); } return new Stats(st); },
        accessSync: function (p) { if (!fs.existsSync(p)) throw fsError('ENOENT', 'access', p); },
        readFileSync: function (p, o) {
            var r = rel(p), buf = r === null ? null : cs('fs', 'read', r);
            if (buf === null) { if (r !== null && cs('fs', 'stat', r)) throw fsError('EISDIR', 'read', p); throw fsError('ENOENT', 'open', p); }
            var enc = typeof o === 'string' ? o : o && o.encoding;
            var b = new Buffer(buf);
            return enc ? b.toString(enc) : b;
        },
        writeFileSync: function (p, v, o) { call('write', p, data(v, o), false); },
        appendFileSync: function (p, v, o) { call('write', p, data(v, o), true); },
        mkdirSync: function (p, o) {
            var r = rel(p);
            if (r === null) throw fsError('EACCES', 'mkdir', p);
            var st = cs('fs', 'stat', r);
            if (st) { if (o && o.recursive) return undefined; throw fsError('EEXIST', 'mkdir', p); }
            if (!(o && o.recursive)) { var parent = path.dirname(path.resolve(p)); var pr = rel(parent); if (pr === null || !cs('fs', 'stat', pr)) throw fsError('ENOENT', 'mkdir', p); }
            call('mkdir', p);
        },
        rmdirSync: function (p) { call('rmdir', p); },
        rmSync: function (p, o) {
            var r = rel(p), st = r === null ? null : cs('fs', 'stat', r);
            if (!st) { if (o && o.force) return; throw fsError('ENOENT', 'rm', p); }
            if (st[0]) { if (o && o.recursive) fs.readdirSync(p).forEach(function (n) { fs.rmSync(path.join(p, n), o); }); call('rmdir', p); }
            else call('unlink', p);
        },
        unlinkSync: function (p) { call('unlink', p); },
        renameSync: function (a, b) { var to = rel(b); if (to === null) throw fsError('EACCES', 'rename', b); call('rename', a, to); },
        copyFileSync: function (a, b) { var to = rel(b); if (to === null) throw fsError('EACCES', 'copyfile', b); call('copy', a, to); },
        readdirSync: function (p, o) {
            var r = rel(p), l = r === null ? null : cs('fs', 'list', r);
            if (l === null) throw fsError(r !== null && cs('fs', 'stat', r) ? 'ENOTDIR' : 'ENOENT', 'scandir', p);
            if (o && o.withFileTypes) return l.map(function (n) { var st = cs('fs', 'stat', (r ? r + '/' : '') + n) || [false, 0]; return { name: n, isDirectory: function () { return st[0]; }, isFile: function () { return !st[0]; } }; });
            return l;
        },
        realpathSync: function (p) { return path.resolve(p); },
        openSync: function () { throw fsError('ENOSYS', 'open', ''); },
        closeSync: function () {},
        watch: function () { return { close: function () {} }; }
    };
    fs.lstatSync = fs.statSync;
    // Callback and promise forms run on the next timer turn.
    ['stat', 'lstat', 'access', 'readFile', 'writeFile', 'appendFile', 'mkdir', 'rmdir', 'rm', 'unlink', 'rename', 'copyFile', 'readdir', 'realpath'].forEach(function (n) {
        var sync = fs[n + 'Sync'];
        fs[n] = function () {
            var args = Array.prototype.slice.call(arguments), cb = typeof args[args.length - 1] === 'function' ? args.pop() : null;
            global.setTimeout(function () {
                var r, e = null;
                try { r = sync.apply(fs, args); } catch (x) { e = x; }
                if (cb) cb(e, r);
            }, 0);
        };
    });
    fs.exists = function (p, cb) { var r = fs.existsSync(p); global.setTimeout(function () { cb(r); }, 0); };
    fs.promises = {};
    Object.keys(fs).forEach(function (n) {
        if (/Sync$/.test(n)) {
            var sync = fs[n];
            fs.promises[n.slice(0, -4)] = function () { var args = arguments; return new Promise(function (ok, fail) { try { ok(sync.apply(fs, args)); } catch (e) { fail(e); } }); };
        }
    });

    // ---- os, process, nw ------------------------------------------------------------
    var os = { platform: function () { return 'win32'; }, type: function () { return 'Windows_NT'; }, release: function () { return '10.0.19045'; }, arch: function () { return 'x64'; }, homedir: function () { return ROOT; }, tmpdir: function () { return ROOT + '/.tmp'; }, hostname: function () { return 'crysirror'; }, EOL: '\r\n', cpus: function () { return [{}, {}, {}, {}]; }, totalmem: function () { return 8 * 1024 * 1024 * 1024; }, freemem: function () { return 4 * 1024 * 1024 * 1024; } };
    var listeners = {};
    var processObj = {
        platform: 'win32', arch: 'x64', env: {}, argv: ['nw', mainFile], execPath: ROOT + '/Game.exe', pid: 1, title: 'nw',
        version: 'v14.15.0', versions: { node: '14.15.0', nw: '0.50.3', chromium: '87.0.4280.141', v8: '8.7' },
        mainModule: { filename: mainFile },
        cwd: function () { return ROOT; },
        chdir: function () {},
        exit: function () { global.close(); },
        nextTick: function (f) { var a = Array.prototype.slice.call(arguments, 1); Promise.resolve().then(function () { f.apply(null, a); }); },
        hrtime: function (prev) { var t = performance.now(), s = Math.floor(t / 1000), n = Math.floor((t % 1000) * 1e6); if (prev) { s -= prev[0]; n -= prev[1]; if (n < 0) { s--; n += 1e9; } } return [s, n]; },
        memoryUsage: function () { return { rss: 0, heapTotal: 0, heapUsed: 0, external: 0 }; },
        uptime: function () { return performance.now() / 1000; },
        on: function (e, f) { (listeners[e] = listeners[e] || []).push(f); return processObj; },
        once: function (e, f) { return processObj.on(e, f); },
        off: function () { return processObj; }, removeListener: function () { return processObj; }, removeAllListeners: function () { return processObj; },
        emit: function (e) { var a = Array.prototype.slice.call(arguments, 1); (listeners[e] || []).forEach(function (f) { f.apply(null, a); }); },
        stdout: { write: function (s) { cs('log', 1, String(s)); } }, stderr: { write: function (s) { cs('log', 2, String(s)); } }
    };
    processObj.hrtime.bigint = function () { return BigInt(Math.floor(performance.now() * 1e6)); };
    global.process = processObj;
    global.global = global;
    global.__dirname = path.dirname(mainFile);
    global.__filename = mainFile;

    var fullscreen = false;
    function NwWindow() { this.title = document.title; this.x = 0; this.y = 0; this.zoomLevel = 0; this.menu = null; this._ev = {}; this.window = global; }
    NwWindow.prototype = {
        on: function (e, f) { (this._ev[e] = this._ev[e] || []).push(f); return this; },
        once: function (e, f) { return this.on(e, f); },
        removeListener: function () { return this; }, removeAllListeners: function () { return this; },
        close: function (force) {
            var l = this._ev.close;
            if (l && l.length && !force) { var self = this; l.forEach(function (f) { f.call(self); }); return; }
            global.close();
        },
        showDevTools: function () {}, closeDevTools: function () {}, isDevToolsOpen: function () { return false; },
        focus: function () {}, blur: function () {}, show: function () {}, hide: function () {}, minimize: function () {}, restore: function () {}, maximize: function () {}, unmaximize: function () {},
        enterFullscreen: function () { fullscreen = true; }, leaveFullscreen: function () { fullscreen = false; }, toggleFullscreen: function () { fullscreen = !fullscreen; },
        get isFullscreen() { return fullscreen; }, set isFullscreen(v) { fullscreen = !!v; },
        resizeTo: function (w, h) { cs('log', 1, 'window resize ' + w + 'x' + h); }, resizeBy: function () {}, moveTo: function (x, y) { this.x = x; this.y = y; }, moveBy: function () {}, setPosition: function () {},
        setResizable: function () {}, setAlwaysOnTop: function () {}, setMinimumSize: function () {}, setMaximumSize: function () {}, requestAttention: function () {}, reload: function () {}, reloadIgnoringCache: function () {},
        get width() { return global.innerWidth; }, get height() { return global.innerHeight; }, set width(v) {}, set height(v) {},
        cookies: { get: function () {}, set: function () {}, remove: function () {} }
    };
    var theWindow = new NwWindow();
    function Menu(o) { this.items = []; this.type = o && o.type; }
    Menu.prototype = { append: function (i) { this.items.push(i); }, insert: function (i, n) { this.items.splice(n, 0, i); }, remove: function (i) { var k = this.items.indexOf(i); if (k >= 0) this.items.splice(k, 1); }, removeAt: function (n) { this.items.splice(n, 1); }, popup: function () {}, createMacBuiltin: function () {} };
    function MenuItem(o) { for (var k in o) this[k] = o[k]; }
    var nwApi = {
        App: { argv: [], fullArgv: [], dataPath: ROOT + '/.nwdata', manifest: { name: 'Game', main: (appRoot ? appRoot + '/' : '') + 'index.html', window: {} }, quit: function () { global.close(); }, closeAllWindows: function () { global.close(); }, clearCache: function () {}, on: function () {}, getProxyForURL: function () { return ''; }, setProxyConfig: function () {} },
        Window: { get: function () { return theWindow; }, open: function (url, o, cb) { cs('log', 2, 'nw.Window.open ignored: ' + url); if (cb) cb(null); } },
        Shell: { openExternal: function (u) { cs('log', 1, 'open external: ' + u); }, openItem: function () {}, showItemInFolder: function () {} },
        Screen: { Init: function () {}, screens: [{ bounds: { x: 0, y: 0, width: 1920, height: 1080 }, work_area: { x: 0, y: 0, width: 1920, height: 1040 }, scaleFactor: 1 }], on: function () {} },
        Clipboard: { get: function () { var c = { get: function () { return ''; }, set: function () {}, clear: function () {} }; return c; } },
        Menu: Menu, MenuItem: MenuItem,
        Shortcut: function () {}, Tray: function () {}
    };
    global.nw = nwApi;

    var modules = { fs: fs, path: path, os: os, 'nw.gui': nwApi, buffer: { Buffer: Buffer }, process: processObj, 'fs/promises': fs.promises,
        util: { inspect: function (v) { try { return JSON.stringify(v); } catch (e) { return String(v); } }, format: function () { return Array.prototype.join.call(arguments, ' '); }, inherits: function (c, p) { c.super_ = p; c.prototype = Object.create(p.prototype, { constructor: { value: c } }); }, promisify: function (f) { return function () { var a = Array.prototype.slice.call(arguments); return new Promise(function (ok, fail) { a.push(function (e, r) { if (e) fail(e); else ok(r); }); f.apply(null, a); }); }; }, TextEncoder: global.TextEncoder, TextDecoder: global.TextDecoder },
        events: { EventEmitter: function () { this._e = {}; } }
    };
    modules.events.EventEmitter.prototype = { on: function (e, f) { (this._e[e] = this._e[e] || []).push(f); return this; }, emit: function (e) { var a = Array.prototype.slice.call(arguments, 1); (this._e[e] || []).forEach(function (f) { f.apply(null, a); }); return true; }, removeListener: function () { return this; } };
    global.require = function (name) {
        name = String(name).replace(/^node:/, '');
        if (Object.prototype.hasOwnProperty.call(modules, name)) return modules[name];
        // Script modules inside the game folder (CommonJS).
        var r = rel(name.charAt(0) === '.' ? path.join(path.dirname(mainFile), name) : name.charAt(0) === '/' ? name : null);
        if (r !== null) {
            var file = /\.js(on)?$/.test(r) ? r : r + '.js';
            var buf = cs('fs', 'read', file);
            if (buf !== null) {
                var text = new TextDecoder().decode(new Uint8Array(buf));
                if (/\.json$/.test(file)) return JSON.parse(text);
                if (!moduleCache[file]) {
                    var module = { exports: {} };
                    moduleCache[file] = module;
                    (0, eval)('(function (exports, require, module, __filename, __dirname) {' + text + '\n})')(module.exports, global.require, module, ROOT + '/' + file, path.dirname(ROOT + '/' + file));
                }
                return moduleCache[file].exports;
            }
        }
        var e = new Error("Cannot find module '" + name + "'");
        e.code = 'MODULE_NOT_FOUND';
        throw e;
    };
    var moduleCache = {};
    global.require.resolve = function (n) { return n; };
    global.require.cache = moduleCache;
})(this);
