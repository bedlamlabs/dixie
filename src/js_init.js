globalThis.window = globalThis;
globalThis.self = globalThis;

// Fetch + storage shims backed by Rust bindings installed in execute().
class __Resp {
  constructor(j) { this.ok = j.ok; this.status = j.status; this.statusText = j.statusText || ''; this.url = j.url; this._body = j.body || ''; this.headers = { get: function () { return null; } }; }
  async text() { return this._body; }
  async json() { return JSON.parse(this._body); }
  async arrayBuffer() {
    var s = this._body, out = new Uint8Array(s.length);
    for (var i = 0; i < s.length; i++) out[i] = s.charCodeAt(i) & 255;
    return out.buffer;
  }
  async blob() { return { type: '', size: this._body.length, text: async function () { return this._body; } }; }
  clone() { return new __Resp({ ok: this.ok, status: this.status, statusText: this.statusText, url: this.url, body: this._body }); }
}
globalThis.Headers = class Headers { constructor() { this._m = {}; } get(k) { return this._m[String(k).toLowerCase()] || null; } set(k, v) { this._m[String(k).toLowerCase()] = String(v); } has(k) { return Object.prototype.hasOwnProperty.call(this._m, String(k).toLowerCase()); } delete(k) { delete this._m[String(k).toLowerCase()]; } forEach(cb) { var m = this._m; Object.keys(m).forEach(function (k) { cb(m[k], k, this); }.bind(this)); } };
globalThis.Response = class Response { constructor(body, init) { init = init || {}; this._body = body == null ? '' : String(body); this.ok = init.status === undefined || (init.status >= 200 && init.status < 300); this.status = init.status === undefined ? 200 : init.status; this.url = init.url || ''; } async text() { return this._body; } async json() { return JSON.parse(this._body); } };
globalThis.Request = class Request { constructor(input, init) { init = init || {}; this.url = String(input); this.method = (init.method || 'GET').toUpperCase(); this.headers = init.headers || {}; this.body = init.body || null; this.signal = init.signal || null; } };
globalThis.__Resp = __Resp;
globalThis.fetch = function (u, o) {
  return globalThis.__dixieFetchAsync(String(u), o || {}).then(function (raw) {
    var j = JSON.parse(raw);
    if (j.error) throw new TypeError(j.error);
    return new __Resp(j);
  });
};
globalThis.localStorage = {
  getItem: function (k) { var v = globalThis.__storeGet(String(k)); return v === undefined ? null : v; },
  setItem: function (k, v) { globalThis.__storeSet(String(k), String(v)); },
  removeItem: function (k) { globalThis.__storeRemove(String(k)); },
  clear: function () {},
  key: function () { return null; }
};
globalThis.sessionStorage = globalThis.localStorage;
globalThis.XMLHttpRequest = class XMLHttpRequest {
  constructor() { this.readyState = 0; this.status = 0; this.statusText = ''; this.responseText = ''; this.response = ''; this.responseType = ''; this.onreadystatechange = null; this.onload = null; this.onerror = null; this.onloadend = null; this._headers = {}; }
  open(m, u) { this._method = m; this._url = String(u); this.readyState = 1; }
  setRequestHeader(k, v) { this._headers[k] = v; }
  getAllResponseHeaders() { return ''; }
  getResponseHeader() { return null; }
  abort() { this.readyState = 0; }
  send() {
    var self = this;
    this.status = 200; this.statusText = 'OK'; this.responseText = ''; this.response = this.responseType === 'json' ? null : ''; this.readyState = 4;
    if (self.onreadystatechange) self.onreadystatechange();
    if (self.onload) self.onload();
    if (self.onloadend) self.onloadend();
  }
};
globalThis.MessageChannel = class MessageChannel {
  constructor() {
    var port1 = { onmessage: null, addEventListener: function (t, cb) { if (t === 'message') port1.onmessage = cb; }, removeEventListener: function () {}, postMessage: function (m) { setTimeout(function () { if (port2.onmessage) port2.onmessage({ data: m }); }, 0); } };
    var port2 = { onmessage: null, addEventListener: function (t, cb) { if (t === 'message') port2.onmessage = cb; }, removeEventListener: function () {}, postMessage: function (m) { setTimeout(function () { if (port1.onmessage) port1.onmessage({ data: m }); }, 0); } };
    port1.start = function () {}; port2.start = function () {};
    port1.close = function () {}; port2.close = function () {};
    this.port1 = port1;
    this.port2 = port2;
  }
};
globalThis.Image = function Image(width, height) {
  var img = document.createElement('img');
  if (width !== undefined) img.width = width;
  if (height !== undefined) img.height = height;
  return img;
};
globalThis.customElements = {
  _defs: {},
  define: function (name, ctor) { this._defs[String(name)] = ctor; },
  get: function (name) { return this._defs[String(name)]; },
  whenDefined: function (name) { var self = this; return Promise.resolve(this._defs[String(name)] || function () {}); },
  upgrade: function () {}
};
globalThis.ResizeObserver = class ResizeObserver { observe() {} unobserve() {} disconnect() {} };
globalThis.IntersectionObserver = class IntersectionObserver {
  constructor(cb) { this._cb = cb; }
  observe(el) { if (this._cb) this._cb([{ isIntersecting: true, target: el, intersectionRatio: 1 }], this); }
  unobserve() {} disconnect() {} takeRecords() { return []; }
};
globalThis.top = globalThis;
globalThis.parent = globalThis;
globalThis.frames = globalThis;
globalThis.global = globalThis;
globalThis.__dixieTimers = [];

// ---------------------------------------------------------------------------
// Browser base64 (btoa/atob), Latin1 semantics per HTML spec.
// ---------------------------------------------------------------------------
(function () {
  var chars = 'ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/=';
  globalThis.btoa = function (input) {
    var s = String(input);
    var out = '';
    for (var i = 0; i < s.length; i += 3) {
      var c1 = s.charCodeAt(i);
      if (c1 > 255) throw new TypeError('InvalidCharacterError: btoa input is outside Latin1');
      var has2 = i + 1 < s.length, has3 = i + 2 < s.length;
      var c2 = has2 ? s.charCodeAt(i + 1) : 0;
      var c3 = has3 ? s.charCodeAt(i + 2) : 0;
      if (has2 && c2 > 255) throw new TypeError('InvalidCharacterError: btoa input is outside Latin1');
      if (has3 && c3 > 255) throw new TypeError('InvalidCharacterError: btoa input is outside Latin1');
      var e1 = c1 >> 2;
      var e2 = ((c1 & 3) << 4) | (c2 >> 4);
      var e3 = ((c2 & 15) << 2) | (c3 >> 6);
      var e4 = c3 & 63;
      out += chars.charAt(e1) + chars.charAt(e2) + (has2 ? chars.charAt(e3) : '=') + (has3 ? chars.charAt(e4) : '=');
    }
    return out;
  };
  globalThis.atob = function (input) {
    var s = String(input).replace(/[\t\n\f\r ]+/g, '');
    if (s.length % 4 === 1) throw new TypeError('InvalidCharacterError: invalid atob length');
    while (s.length % 4 !== 0) s += '=';
    var out = '';
    for (var i = 0; i < s.length; i += 4) {
      var a = chars.indexOf(s.charAt(i));
      var b = chars.indexOf(s.charAt(i + 1));
      var c = chars.indexOf(s.charAt(i + 2));
      var d = chars.indexOf(s.charAt(i + 3));
      if (a < 0 || b < 0 || c < 0 || d < 0) throw new TypeError('InvalidCharacterError: invalid atob character');
      var n = (a << 18) | (b << 12) | ((c & 63) << 6) | (d & 63);
      out += String.fromCharCode((n >> 16) & 255);
      if (c !== 64) out += String.fromCharCode((n >> 8) & 255);
      if (d !== 64) out += String.fromCharCode(n & 255);
    }
    return out;
  };
})();

// ---------------------------------------------------------------------------
// performance (Date-backed; monotonic enough for page bootstraps).
// ---------------------------------------------------------------------------
(function () {
  var start = Date.now();
  var entries = [];
  function entry(name, type, startTime, duration, detail) {
    return {
      name: String(name), entryType: type, startTime: Number(startTime) || 0,
      duration: Number(duration) || 0, detail: detail === undefined ? null : detail,
      toJSON: function () { return { name: this.name, entryType: this.entryType, startTime: this.startTime, duration: this.duration }; }
    };
  }
  var perf = {
    timeOrigin: start,
    now: function () { return Date.now() - start; },
    mark: function (name, options) {
      var e = entry(name, 'mark', perf.now(), 0, options && options.detail);
      entries.push(e); return e;
    },
    measure: function (name, startMark, endMark, options) {
      var t0 = 0, t1 = perf.now();
      var find = function (m) { for (var i = 0; i < entries.length; i++) if (entries[i].name === m) return entries[i].startTime; return 0; };
      if (typeof startMark === 'string') t0 = find(startMark);
      else if (typeof startMark === 'number') t0 = startMark;
      if (typeof endMark === 'string') t1 = find(endMark);
      var e = entry(name, 'measure', t0, Math.max(0, t1 - t0), options && options.detail);
      entries.push(e); return e;
    },
    getEntries: function () { return entries.slice(); },
    getEntriesByType: function (t) { return entries.filter(function (e) { return e.entryType === t; }); },
    getEntriesByName: function (n, t) { return entries.filter(function (e) { return e.name === n && (!t || e.entryType === t); }); },
    clearMarks: function (n) { entries = entries.filter(function (e) { return e.entryType !== 'mark' || (n !== undefined && e.name !== n); }); },
    clearMeasures: function (n) { entries = entries.filter(function (e) { return e.entryType !== 'measure' || (n !== undefined && e.name !== n); }); },
    clearResourceTimings: function () {},
    setResourceTimingBufferSize: function () {},
    toJSON: function () { return { timeOrigin: this.timeOrigin, now: this.now() }; }
  };
  globalThis.performance = perf;
})();

// ---------------------------------------------------------------------------
// Intl (minimal, self-contained English-oriented subset backed by JS).
// ---------------------------------------------------------------------------
(function () {
  var IntlObj = globalThis.Intl = globalThis.Intl || {};
  function toList(locales) {
    if (locales == null) return [];
    if (typeof locales === 'string') return locales.split(',').map(function (s) { return s.trim(); }).filter(Boolean);
    if (Array.isArray(locales)) return locales.map(String);
    return [String(locales)];
  }
  function canonicalize(tag) {
    var parts = String(tag || 'en-US').replace(/_/g, '-').split('-');
    if (!parts[0]) parts[0] = 'en';
    parts[0] = parts[0].toLowerCase();
    for (var i = 1; i < parts.length; i++) {
      if (parts[i].length === 2) parts[i] = parts[i].toUpperCase();
      else if (parts[i].length === 4) parts[i] = parts[i].charAt(0).toUpperCase() + parts[i].slice(1).toLowerCase();
    }
    return parts.join('-');
  }
  IntlObj.getCanonicalLocales = function (locales) {
    var out = [];
    toList(locales).forEach(function (l) { var c = canonicalize(l); if (out.indexOf(c) < 0) out.push(c); });
    return out;
  };
  function Locale(tag, options) {
    if (!(this instanceof Locale)) throw new TypeError("Locale constructor requires 'new'");
    var c = canonicalize(tag || 'en-US');
    var parts = c.split('-');
    this._tag = c;
    this.language = parts[0];
    this.script = (parts[1] && parts[1].length === 4) ? parts[1] : undefined;
    this.region = undefined;
    for (var i = 1; i < parts.length; i++) if (parts[i].length === 2 && parts[i] !== this.script) this.region = parts[i];
    this.baseName = [this.language, this.script, this.region].filter(Boolean).join('-');
    options = options || {};
    this.calendar = options.calendar;
    this.numberingSystem = options.numberingSystem;
    this.hourCycle = options.hourCycle;
    this.timeZone = options.timeZone;
  }
  Locale.prototype.toString = function () { return this._tag; };
  Locale.prototype.maximize = function () { return this; };
  Locale.prototype.minimize = function () { return this; };
  IntlObj.Locale = Locale;

  function NumberFormat(locales, options) {
    if (!(this instanceof NumberFormat)) return new NumberFormat(locales, options);
    options = options || {};
    this._locale = canonicalize(toList(locales)[0] || 'en-US');
    this._style = options.style || 'decimal';
    this._currency = options.currency || 'USD';
    this._useGrouping = options.useGrouping !== false;
    var minFD = options.minimumFractionDigits;
    var maxFD = options.maximumFractionDigits;
    if (maxFD === undefined) maxFD = this._style === 'currency' ? 2 : (this._style === 'percent' ? 0 : 3);
    if (minFD === undefined) minFD = this._style === 'currency' ? 2 : 0;
    this._minFD = Math.max(0, Math.min(20, Number(minFD)));
    this._maxFD = Math.max(this._minFD, Math.min(20, Number(maxFD)));
    this._notation = options.notation || 'standard';
    this._compactDisplay = options.compactDisplay || 'short';
  }
  NumberFormat.prototype.resolvedOptions = function () {
    return { locale: this._locale, numberingSystem: 'latn', style: this._style, currency: this._style === 'currency' ? this._currency : undefined, minimumFractionDigits: this._minFD, maximumFractionDigits: this._maxFD, useGrouping: this._useGrouping, notation: this._notation };
  };
  NumberFormat.prototype._format = function (value) {
    var n = Number(value);
    if (isNaN(n)) return 'NaN';
    if (!isFinite(n)) return n > 0 ? '∞' : '-∞';
    var v = this._style === 'percent' ? n * 100 : n;
    if (this._notation === 'compact') {
      var a = Math.abs(v);
      if (a >= 1e12) return (v / 1e12).toFixed(1).replace(/\.0$/, '') + 'T';
      if (a >= 1e9) return (v / 1e9).toFixed(1).replace(/\.0$/, '') + 'B';
      if (a >= 1e6) return (v / 1e6).toFixed(1).replace(/\.0$/, '') + 'M';
      if (a >= 1e3) return (v / 1e3).toFixed(1).replace(/\.0$/, '') + 'K';
    }
    var s = Math.abs(v).toFixed(this._maxFD);
    if (this._maxFD > this._minFD) {
      var pair = s.split('.');
      var fp = (pair[1] || '').replace(/0+$/, '');
      while (fp.length < this._minFD) fp += '0';
      s = fp ? pair[0] + '.' + fp : pair[0];
    }
    if (this._useGrouping) {
      var p = s.split('.');
      p[0] = p[0].replace(/\B(?=(\d{3})+(?!\d))/g, ',');
      s = p[1] ? p[0] + '.' + p[1] : p[0];
    }
    var sign = v < 0 ? '-' : '';
    if (this._style === 'currency') {
      var sym = { USD: '$', EUR: '€', GBP: '£', JPY: '¥', CAD: 'CA$', AUD: 'A$', CNY: '¥', INR: '₹' }[this._currency] || (this._currency + ' ');
      return sign + sym + s;
    }
    if (this._style === 'percent') return sign + s + '%';
    return sign + s;
  };
  Object.defineProperty(NumberFormat.prototype, 'format', { configurable: true, get: function () { var self = this; return function (v) { return self._format(v); }; } });
  NumberFormat.prototype.formatToParts = function (value) {
    var out = this._format(value);
    return [{ type: 'literal', value: out }];
  };
  IntlObj.NumberFormat = NumberFormat;

  var MONTHS = ['January','February','March','April','May','June','July','August','September','October','November','December'];
  var MONTHS_SHORT = ['Jan','Feb','Mar','Apr','May','Jun','Jul','Aug','Sep','Oct','Nov','Dec'];
  var DAYS = ['Sunday','Monday','Tuesday','Wednesday','Thursday','Friday','Saturday'];
  var DAYS_SHORT = ['Sun','Mon','Tue','Wed','Thu','Fri','Sat'];
  function pad2(n) { return n < 10 ? '0' + n : String(n); }
  function DateTimeFormat(locales, options) {
    if (!(this instanceof DateTimeFormat)) return new DateTimeFormat(locales, options);
    this._locale = canonicalize(toList(locales)[0] || 'en-US');
    this._opts = options || {};
  }
  DateTimeFormat.prototype.resolvedOptions = function () {
    return { locale: this._locale, calendar: 'gregory', numberingSystem: 'latn', timeZone: this._opts.timeZone || 'UTC', hour12: this._opts.hour12 };
  };
  DateTimeFormat.prototype._format = function (date) {
    var d = date === undefined ? new Date() : (date instanceof Date ? date : new Date(date));
    if (isNaN(d.getTime())) return 'Invalid Date';
    var o = this._opts;
    if (o.dateStyle || o.timeStyle) {
      var out = '';
      if (o.dateStyle) {
        if (o.dateStyle === 'full') out += DAYS[d.getDay()] + ', ' + MONTHS[d.getMonth()] + ' ' + d.getDate() + ', ' + d.getFullYear();
        else if (o.dateStyle === 'long') out += MONTHS[d.getMonth()] + ' ' + d.getDate() + ', ' + d.getFullYear();
        else if (o.dateStyle === 'medium') out += MONTHS_SHORT[d.getMonth()] + ' ' + d.getDate() + ', ' + d.getFullYear();
        else out += pad2(d.getMonth() + 1) + '/' + pad2(d.getDate()) + '/' + String(d.getFullYear()).slice(-2);
      }
      if (o.timeStyle) {
        if (out) out += ', ';
        var hour = d.getHours();
        if (o.hour12 !== false) { var h12 = hour % 12 || 12; out += h12 + ':' + pad2(d.getMinutes()) + (o.timeStyle === 'short' ? ' ' + (hour < 12 ? 'AM' : 'PM') : ':' + pad2(d.getSeconds()) + ' ' + (hour < 12 ? 'AM' : 'PM')); }
        else out += pad2(hour) + ':' + pad2(d.getMinutes()) + (o.timeStyle === 'short' ? '' : ':' + pad2(d.getSeconds()));
      }
      return out;
    }
    var has = function (k) { return Object.prototype.hasOwnProperty.call(o, k); };
    if (!has('year') && !has('month') && !has('day') && !has('hour') && !has('minute') && !has('second') && !has('weekday')) {
      return pad2(d.getMonth() + 1) + '/' + pad2(d.getDate()) + '/' + d.getFullYear();
    }
    var parts = [];
    if (o.weekday) parts.push(o.weekday === 'long' ? DAYS[d.getDay()] : DAYS_SHORT[d.getDay()]);
    if (o.year) parts.push(o.year === '2-digit' ? pad2(d.getFullYear() % 100) : String(d.getFullYear()));
    if (o.month) parts.push(o.month === 'long' ? MONTHS[d.getMonth()] : (o.month === 'numeric' ? String(d.getMonth() + 1) : pad2(d.getMonth() + 1)));
    if (o.day) parts.push(o.day === '2-digit' ? pad2(d.getDate()) : String(d.getDate()));
    if (o.hour) {
      var h = d.getHours();
      if (o.hour12 !== false) { h = h % 12 || 12; parts.push((o.hour === '2-digit' ? pad2(h) : String(h)) + ':' + pad2(d.getMinutes())); parts.push(h < 12 ? 'AM' : 'PM'); }
      else parts.push(pad2(h) + ':' + pad2(d.getMinutes()));
    } else if (o.minute) parts.push(pad2(d.getMinutes()));
    if (o.second) parts.push(pad2(d.getSeconds()));
    return parts.join(o.month === 'long' || o.weekday === 'long' ? ' ' : '/');
  };
  Object.defineProperty(DateTimeFormat.prototype, 'format', { configurable: true, get: function () { var self = this; return function (d) { return self._format(d); }; } });
  DateTimeFormat.prototype.formatToParts = function (date) {
    return [{ type: 'literal', value: this._format(date) }];
  };
  IntlObj.DateTimeFormat = DateTimeFormat;

  function Collator(locales, options) {
    if (!(this instanceof Collator)) return new Collator(locales, options);
    this._locale = canonicalize(toList(locales)[0] || 'en-US');
    this._opts = options || {};
  }
  Collator.prototype.compare = function (a, b) {
    var x = String(a), y = String(b);
    if (this._opts.sensitivity === 'base') { x = x.toLowerCase(); y = y.toLowerCase(); }
    return x < y ? -1 : (x > y ? 1 : 0);
  };
  Collator.prototype.resolvedOptions = function () { return { locale: this._locale, sensitivity: this._opts.sensitivity || 'variant', numeric: !!this._opts.numeric }; };
  IntlObj.Collator = Collator;

  function PluralRules(locales, options) {
    if (!(this instanceof PluralRules)) return new PluralRules(locales, options);
    this._locale = canonicalize(toList(locales)[0] || 'en-US');
    this._opts = options || {};
  }
  PluralRules.prototype.select = function (n) {
    n = Math.abs(Number(n));
    if (this._opts.type === 'ordinal') {
      var m10 = n % 10, m100 = n % 100;
      if (m10 === 1 && m100 !== 11) return 'one';
      if (m10 === 2 && m100 !== 12) return 'two';
      if (m10 === 3 && m100 !== 13) return 'few';
      return 'other';
    }
    return n === 1 ? 'one' : 'other';
  };
  PluralRules.prototype.resolvedOptions = function () { return { locale: this._locale, type: this._opts.type || 'cardinal', pluralCategories: ['one', 'other'] }; };
  IntlObj.PluralRules = PluralRules;

  function RelativeTimeFormat(locales, options) {
    if (!(this instanceof RelativeTimeFormat)) return new RelativeTimeFormat(locales, options);
    this._locale = canonicalize(toList(locales)[0] || 'en-US');
    this._opts = options || {};
  }
  RelativeTimeFormat.prototype.format = function (value, unit) {
    var n = Number(value);
    var u = String(unit || '');
    if (u.indexOf('s') !== u.length - 1) u += 's';
    var abs = Math.abs(n);
    var words = { seconds: 'second', minutes: 'minute', hours: 'hour', days: 'day', weeks: 'week', months: 'month', quarters: 'quarter', years: 'year' };
    var w = words[u] || u;
    if (this._opts.numeric === 'auto') {
      if (n === 0 && u === 'seconds') return 'now';
      if (abs === 1 && u === 'days') return n < 0 ? 'yesterday' : 'tomorrow';
      if (abs === 1 && u === 'years') return n < 0 ? 'last year' : 'next year';
    }
    return (n < 0 ? abs + ' ' + w + 's ago' : 'in ' + n + ' ' + w + (n === 1 ? '' : 's'));
  };
  RelativeTimeFormat.prototype.formatToParts = function (v, u) { return [{ type: 'literal', value: this.format(v, u) }]; };
  RelativeTimeFormat.prototype.resolvedOptions = function () { return { locale: this._locale, numeric: this._opts.numeric || 'always', style: this._opts.style || 'long' }; };
  IntlObj.RelativeTimeFormat = RelativeTimeFormat;

  function ListFormat(locales, options) {
    if (!(this instanceof ListFormat)) return new ListFormat(locales, options);
    this._locale = canonicalize(toList(locales)[0] || 'en-US');
    this._opts = options || {};
  }
  ListFormat.prototype.format = function (list) {
    var arr = [];
    if (list != null) { var it = list[Symbol.iterator] ? list[Symbol.iterator]() : null; if (it) { for (var step = it.next(); !step.done; step = it.next()) arr.push(String(step.value)); } else arr = Array.prototype.map.call(list, String); }
    if (arr.length === 0) return '';
    if (arr.length === 1) return arr[0];
    var t = this._opts.type || 'conjunction';
    var word = t === 'disjunction' ? 'or' : 'and';
    if (arr.length === 2) return arr[0] + ' ' + word + ' ' + arr[1];
    return arr.slice(0, -1).join(', ') + ', ' + word + ' ' + arr[arr.length - 1];
  };
  ListFormat.prototype.formatToParts = function (l) { return [{ type: 'element', value: this.format(l) }]; };
  ListFormat.prototype.resolvedOptions = function () { return { locale: this._locale, type: this._opts.type || 'conjunction', style: this._opts.style || 'long' }; };
  IntlObj.ListFormat = ListFormat;

  function DisplayNames(locales, options) {
    if (!(this instanceof DisplayNames)) return new DisplayNames(locales, options);
    this._locale = canonicalize(toList(locales)[0] || 'en-US');
    this._opts = options || {};
  }
  DisplayNames.prototype.of = function (code) { return String(code); };
  DisplayNames.prototype.resolvedOptions = function () { return { locale: this._locale, style: this._opts.style || 'long', type: this._opts.type || 'language', fallback: this._opts.fallback || 'code' }; };
  IntlObj.DisplayNames = DisplayNames;

  function Segmenter(locales, options) {
    if (!(this instanceof Segmenter)) return new Segmenter(locales, options);
    this._locale = canonicalize(toList(locales)[0] || 'en-US');
    this._opts = options || {};
  }
  Segmenter.prototype.resolvedOptions = function () { return { locale: this._locale, granularity: this._opts.granularity || 'grapheme' }; };
  Segmenter.prototype.segment = function (input) {
    var s = input == null ? '' : String(input);
    var gran = this._opts.granularity || 'grapheme';
    var chunks = [];
    if (gran === 'word') {
      var re = /\s+|[^\s]+/g, m;
      while ((m = re.exec(s))) chunks.push({ segment: m[0], index: m.index, input: s });
    } else if (gran === 'sentence') {
      var re2 = /[^.!?]+[.!?]*\s*/g, m2;
      while ((m2 = re2.exec(s))) if (m2[0]) chunks.push({ segment: m2[0], index: m2.index, input: s });
    } else {
      for (var i = 0; i < s.length; i++) chunks.push({ segment: s.charAt(i), index: i, input: s });
    }
    var out = {};
    out[Symbol.iterator] = function () {
      var i = 0;
      return { next: function () { return i < chunks.length ? { value: chunks[i++], done: false } : { value: undefined, done: true }; } };
    };
    out.containing = function (idx) {
      var n = Number(idx) || 0;
      for (var i = 0; i < chunks.length; i++) if (n >= chunks[i].index && n < chunks[i].index + chunks[i].segment.length) return chunks[i];
      return undefined;
    };
    return out;
  };
  IntlObj.Segmenter = Segmenter;

  IntlObj.supportedValuesOf = function (key) {
    if (key === 'calendar') return ['gregory'];
    if (key === 'collation') return ['default'];
    if (key === 'currency') return ['USD', 'EUR', 'GBP', 'CAD', 'AUD', 'JPY'];
    if (key === 'numberingSystem') return ['latn'];
    if (key === 'timeZone') return ['UTC'];
    if (key === 'unit') return ['day', 'hour', 'minute', 'second'];
    return [];
  };
})();

// ---------------------------------------------------------------------------
// URL + URLSearchParams (minimal WHATWG-compatible subset).
// ---------------------------------------------------------------------------
(function () {
  function URLSearchParams(init) {
    if (!(this instanceof URLSearchParams)) return new URLSearchParams(init);
    this._list = [];
    var list = this._list;
    if (typeof init === 'string') {
      var s = init.replace(/^\?/, '');
      if (s) {
        s.split('&').forEach(function (pair) {
          if (!pair) return;
          var i = pair.indexOf('=');
          var k = i < 0 ? pair : pair.slice(0, i);
          var v = i < 0 ? '' : pair.slice(i + 1);
          list.push([decodeURIComponent(k.replace(/\+/g, ' ')), decodeURIComponent(v.replace(/\+/g, ' '))]);
        });
      }
    } else if (init && typeof init === 'object') {
      if (Array.isArray(init)) init.forEach(function (p) { list.push([String(p[0]), String(p[1])]); });
      else Object.keys(init).forEach(function (k) { list.push([String(k), String(init[k])]); });
    }
  }
  URLSearchParams.prototype.append = function (k, v) { this._list.push([String(k), String(v)]); };
  URLSearchParams.prototype.delete = function (k) { k = String(k); this._list = this._list.filter(function (p) { return p[0] !== k; }); };
  URLSearchParams.prototype.get = function (k) { k = String(k); for (var i = 0; i < this._list.length; i++) if (this._list[i][0] === k) return this._list[i][1]; return null; };
  URLSearchParams.prototype.getAll = function (k) { k = String(k); var out = []; for (var i = 0; i < this._list.length; i++) if (this._list[i][0] === k) out.push(this._list[i][1]); return out; };
  URLSearchParams.prototype.has = function (k) { return this.get(k) !== null; };
  URLSearchParams.prototype.set = function (k, v) {
    k = String(k); v = String(v); var found = false;
    this._list = this._list.filter(function (p) { if (p[0] !== k) return true; if (!found) { found = true; return true; } return false; });
    for (var i = 0; i < this._list.length; i++) if (this._list[i][0] === k) { this._list[i][1] = v; return; }
    this._list.push([k, v]);
  };
  URLSearchParams.prototype.forEach = function (cb, thisArg) { for (var i = 0; i < this._list.length; i++) cb.call(thisArg, this._list[i][1], this._list[i][0], this); };
  URLSearchParams.prototype.keys = function () { return this._list.map(function (p) { return p[0]; })[Symbol.iterator](); };
  URLSearchParams.prototype.values = function () { return this._list.map(function (p) { return p[1]; })[Symbol.iterator](); };
  URLSearchParams.prototype.entries = function () { return this._list.map(function (p) { return [p[0], p[1]]; })[Symbol.iterator](); };
  URLSearchParams.prototype.toString = function () {
    return this._list.map(function (p) { return encodeURIComponent(p[0]).replace(/%20/g, '+') + '=' + encodeURIComponent(p[1]).replace(/%20/g, '+'); }).join('&');
  };
  URLSearchParams.prototype[Symbol.iterator] = URLSearchParams.prototype.entries;
  globalThis.URLSearchParams = URLSearchParams;

  function parseURL(u) {
    var m = /^([a-zA-Z][a-zA-Z0-9+.\-]*):\/\/(?:([^\/?#@]*)@)?(\[[^\]]*\]|[^\/?#:]*)(?::(\d+))?([^?#]*)(\?[^#]*)?(#.*)?$/.exec(String(u));
    if (!m) return null;
    return { scheme: m[1].toLowerCase(), user: m[2] || '', host: m[3] || '', port: m[4] || '', path: m[5] || '/', query: m[6] || '', hash: m[7] || '' };
  }
  function resolveAgainst(base, ref) {
    if (/^[a-zA-Z][a-zA-Z0-9+.\-]*:/.test(ref)) return ref;
    var b = parseURL(base);
    if (!b) return ref;
    if (ref.indexOf('//') === 0) return b.scheme + ':' + ref;
    if (ref.charAt(0) === '/') return b.scheme + '://' + b.host + (b.port ? ':' + b.port : '') + ref;
    if (ref.charAt(0) === '?') return b.scheme + '://' + b.host + (b.port ? ':' + b.port : '') + b.path + ref;
    if (ref.charAt(0) === '#') return b.scheme + '://' + b.host + (b.port ? ':' + b.port : '') + b.path + b.query + ref;
    var dir = b.path.slice(0, b.path.lastIndexOf('/') + 1);
    var joined = [];
    (dir + ref).split('/').forEach(function (seg) { if (seg === '.') return; if (seg === '..') { joined.pop(); return; } joined.push(seg); });
    var path = joined.join('/');
    if (path.charAt(0) !== '/') path = '/' + path;
    return b.scheme + '://' + b.host + (b.port ? ':' + b.port : '') + path;
  }
  function URL(url, base) {
    if (!(this instanceof URL)) throw new TypeError("URL constructor requires 'new'");
    var full = base === undefined ? String(url) : resolveAgainst(String(base), String(url));
    var p = parseURL(full);
    if (!p) throw new TypeError('Invalid URL: ' + full);
    this._p = p;
  }
  URL.prototype.toString = function () { return this.href; };
  URL.prototype.toJSON = function () { return this.href; };
  Object.defineProperties(URL.prototype, {
    href: { get: function () { var p = this._p; return p.scheme + '://' + (p.user ? p.user + '@' : '') + p.host + (p.port ? ':' + p.port : '') + p.path + p.query + p.hash; },
            set: function (v) { var q = parseURL(String(v)); if (!q) throw new TypeError('Invalid URL'); this._p = q; } },
    origin: { get: function () { var p = this._p; return p.scheme + '://' + p.host + (p.port ? ':' + p.port : ''); } },
    protocol: { get: function () { return this._p.scheme + ':'; }, set: function (v) { this._p.scheme = String(v).replace(/:$/, '').toLowerCase(); } },
    username: { get: function () { return this._p.user.split(':')[0] || ''; } },
    password: { get: function () { var i = this._p.user.indexOf(':'); return i < 0 ? '' : this._p.user.slice(i + 1); } },
    host: { get: function () { return this._p.host + (this._p.port ? ':' + this._p.port : ''); } },
    hostname: { get: function () { return this._p.host; }, set: function (v) { this._p.host = String(v); } },
    port: { get: function () { return this._p.port; }, set: function (v) { this._p.port = String(v); } },
    pathname: { get: function () { return this._p.path; }, set: function (v) { this._p.path = String(v).charAt(0) === '/' ? String(v) : '/' + String(v); } },
    search: { get: function () { return this._p.query; }, set: function (v) { v = String(v); this._p.query = v && v.charAt(0) !== '?' ? '?' + v : v; } },
    searchParams: { get: function () { if (!this._sp || this._spQuery !== this._p.query) { this._sp = new URLSearchParams(this._p.query); this._spQuery = this._p.query; } return this._sp; } },
    hash: { get: function () { return this._p.hash; }, set: function (v) { v = String(v); this._p.hash = v && v.charAt(0) !== '#' ? '#' + v : v; } }
  });
  URL.canParse = function (u, b) { try { new URL(u, b); return true; } catch (e) { return false; } };
  globalThis.URL = URL;
})();

// ---------------------------------------------------------------------------
// TextEncoder / TextDecoder (UTF-8 only).
// ---------------------------------------------------------------------------
(function () {
  function utf8Encode(str) {
    var out = [];
    for (var i = 0; i < str.length; i++) {
      var code = str.charCodeAt(i);
      if (code >= 0xD800 && code <= 0xDBFF && i + 1 < str.length) {
        var next = str.charCodeAt(i + 1);
        if (next >= 0xDC00 && next <= 0xDFFF) { code = 0x10000 + ((code - 0xD800) << 10) + (next - 0xDC00); i++; }
      }
      if (code < 0x80) out.push(code);
      else if (code < 0x800) out.push(0xC0 | (code >> 6), 0x80 | (code & 63));
      else if (code < 0x10000) out.push(0xE0 | (code >> 12), 0x80 | ((code >> 6) & 63), 0x80 | (code & 63));
      else out.push(0xF0 | (code >> 18), 0x80 | ((code >> 12) & 63), 0x80 | ((code >> 6) & 63), 0x80 | (code & 63));
    }
    return out;
  }
  function utf8Decode(bytes) {
    var out = '';
    for (var i = 0; i < bytes.length;) {
      var b = bytes[i++];
      var cp;
      if (b < 0x80) cp = b;
      else if (b < 0xE0) cp = ((b & 31) << 6) | (bytes[i++] & 63);
      else if (b < 0xF0) cp = ((b & 15) << 12) | ((bytes[i++] & 63) << 6) | (bytes[i++] & 63);
      else cp = ((b & 7) << 18) | ((bytes[i++] & 63) << 12) | ((bytes[i++] & 63) << 6) | (bytes[i++] & 63);
      if (cp > 0xFFFF) { cp -= 0x10000; out += String.fromCharCode(0xD800 + (cp >> 10), 0xDC00 + (cp & 1023)); }
      else out += String.fromCharCode(cp);
    }
    return out;
  }
  function TextEncoder() {}
  TextEncoder.prototype.encoding = 'utf-8';
  TextEncoder.prototype.encode = function (s) { return new Uint8Array(utf8Encode(s === undefined ? '' : String(s))); };
  function TextDecoder(label) { this.encoding = 'utf-8'; this.fatal = false; this.ignoreBOM = false; }
  TextDecoder.prototype.decode = function (buf) {
    if (!buf) return '';
    var bytes = buf instanceof Uint8Array ? buf : new Uint8Array(buf.buffer || buf, buf.byteOffset || 0, buf.byteLength || buf.length || 0);
    return utf8Decode(bytes);
  };
  globalThis.TextEncoder = TextEncoder;
  globalThis.TextDecoder = TextDecoder;
})();

// ---------------------------------------------------------------------------
// Timers / animation frames / queueMicrotask. Native setTimeout/setInterval
// are one-shot slots in this engine, so intervals and cancellations are
// layered in JS on top of the native setTimeout.
// ---------------------------------------------------------------------------
(function () {
  var nativeST = globalThis.setTimeout;
  var seq = 0;
  var live = {};
  globalThis.setTimeout = function (fn, delay) {
    var id = ++seq;
    var extra = Array.prototype.slice.call(arguments, 2);
    var rec = { repeat: false, fn: fn, extra: extra };
    live[id] = rec;
    nativeST(function () {
      if (!live[id]) return;
      delete live[id];
      if (typeof rec.fn === 'function') rec.fn.apply(globalThis, rec.extra);
    }, delay);
    return id;
  };
  globalThis.setInterval = function (fn, delay) {
    var id = ++seq;
    var extra = Array.prototype.slice.call(arguments, 2);
    var rec = { repeat: true, fn: fn, extra: extra };
    live[id] = rec;
    var ms = Number(delay) || 0;
    if (ms < 0) ms = 0;
    var tick = function () {
      if (!live[id]) return;
      if (typeof rec.fn === 'function') rec.fn.apply(globalThis, rec.extra);
      if (live[id] === rec) nativeST(tick, ms);
    };
    nativeST(tick, ms);
    return id;
  };
  globalThis.clearTimeout = function (id) { delete live[id]; };
  globalThis.clearInterval = globalThis.clearTimeout;
  globalThis.requestAnimationFrame = function (cb) {
    return globalThis.setTimeout(function () { cb(globalThis.performance ? globalThis.performance.now() : Date.now()); }, 16);
  };
  globalThis.cancelAnimationFrame = function (id) { globalThis.clearTimeout(id); };
  globalThis.queueMicrotask = function (cb) { Promise.resolve().then(function () { cb(); }); };
})();

// ---------------------------------------------------------------------------
// DOM constructors + prototype chain. Elements created by Rust get
// HTMLElement.prototype via JS_SetClassProto; document gets Document.prototype.
// ---------------------------------------------------------------------------
(function () {
  function EventTarget() {}
  EventTarget.prototype.addEventListener = function () {};
  EventTarget.prototype.removeEventListener = function () {};
  EventTarget.prototype.dispatchEvent = function () { return true; };

  function Node() { throw new TypeError('Illegal constructor'); }
  Node.prototype = Object.create(EventTarget.prototype);
  Node.prototype.constructor = Node;
  Node.ELEMENT_NODE = 1;
  Node.ATTRIBUTE_NODE = 2;
  Node.TEXT_NODE = 3;
  Node.CDATA_SECTION_NODE = 4;
  Node.ENTITY_REFERENCE_NODE = 5;
  Node.ENTITY_NODE = 6;
  Node.PROCESSING_INSTRUCTION_NODE = 7;
  Node.COMMENT_NODE = 8;
  Node.DOCUMENT_NODE = 9;
  Node.DOCUMENT_TYPE_NODE = 10;
  Node.DOCUMENT_FRAGMENT_NODE = 11;
  Node.NOTATION_NODE = 12;

  function Element() { throw new TypeError('Illegal constructor'); }
  Element.prototype = Object.create(Node.prototype);
  Element.prototype.constructor = Element;
  Element.prototype.addEventListener = function () {};
  Element.prototype.removeEventListener = function () {};
  Element.prototype.className = '';
  Element.prototype.tagName = '';
  Element.prototype.innerHTML = '';
  Element.prototype.textContent = '';

  function HTMLElement() { throw new TypeError('Illegal constructor'); }
  HTMLElement.prototype = Object.create(Element.prototype);
  HTMLElement.prototype.constructor = HTMLElement;
  HTMLElement.prototype.style = {};
  HTMLElement.prototype.dataset = {};

  function SVGElement() { throw new TypeError('Illegal constructor'); }
  SVGElement.prototype = Object.create(Element.prototype);
  SVGElement.prototype.constructor = SVGElement;

  function Document() { throw new TypeError('Illegal constructor'); }
  Document.prototype = Object.create(Node.prototype);
  Document.prototype.constructor = Document;
  Document.prototype.defaultView = globalThis;
  Document.prototype.readyState = 'complete';

  function Text() { throw new TypeError('Illegal constructor'); }
  Text.prototype = Object.create(Node.prototype);
  Text.prototype.constructor = Text;
  function Comment() { throw new TypeError('Illegal constructor'); }
  Comment.prototype = Object.create(Node.prototype);
  Comment.prototype.constructor = Comment;
  function DocumentFragment() { throw new TypeError('Illegal constructor'); }
  DocumentFragment.prototype = Object.create(Node.prototype);
  DocumentFragment.prototype.constructor = DocumentFragment;
  function HTMLDocument() {}
  HTMLDocument.prototype = Document.prototype;

  function makeSub(name) {
    var C = function () { throw new TypeError('Illegal constructor'); };
    C.prototype = Object.create(HTMLElement.prototype);
    C.prototype.constructor = C;
    C.prototype.__dixieTagName = name;
    globalThis[name] = C;
    return C;
  }
  makeSub('HTMLAnchorElement');
  makeSub('HTMLButtonElement');
  makeSub('HTMLCanvasElement');
  makeSub('HTMLDivElement');
  makeSub('HTMLFormElement');
  makeSub('HTMLImageElement');
  makeSub('HTMLInputElement');
  makeSub('HTMLLinkElement');
  makeSub('HTMLLabelElement');
  makeSub('HTMLOptionElement');
  makeSub('HTMLScriptElement');
  makeSub('HTMLSelectElement');
  makeSub('HTMLSpanElement');
  makeSub('HTMLStyleElement');
  makeSub('HTMLTemplateElement');
  makeSub('HTMLTextAreaElement');
  makeSub('HTMLVideoElement');
  makeSub('HTMLIFrameElement');
  makeSub('HTMLMetaElement');
  makeSub('HTMLHeadElement');
  makeSub('HTMLBodyElement');
  makeSub('HTMLHtmlElement');

  globalThis.EventTarget = EventTarget;
  globalThis.Node = Node;
  globalThis.Element = Element;
  globalThis.HTMLElement = HTMLElement;
  globalThis.SVGElement = SVGElement;
  globalThis.Document = Document;
  globalThis.HTMLDocument = HTMLDocument;
  globalThis.Text = Text;
  globalThis.Comment = Comment;
  globalThis.DocumentFragment = DocumentFragment;
  globalThis.__dixieElementProto = HTMLElement.prototype;
  globalThis.__dixieDocumentProto = Document.prototype;

  function Event(type, init) {
    init = init || {};
    this.type = String(type === undefined ? '' : type);
    this.bubbles = !!init.bubbles;
    this.cancelable = !!init.cancelable;
    this.composed = !!init.composed;
    this.defaultPrevented = false;
    this.timeStamp = globalThis.performance ? globalThis.performance.now() : Date.now();
    this.target = null;
    this.currentTarget = null;
    this.eventPhase = 0;
    this.isTrusted = false;
    this.__stopped = false;
    this.__stoppedImmediate = false;
  }
  Event.prototype.preventDefault = function () { if (this.cancelable) this.defaultPrevented = true; };
  Event.prototype.stopPropagation = function () { this.__stopped = true; };
  Event.prototype.stopImmediatePropagation = function () { this.__stopped = true; this.__stoppedImmediate = true; };
  Event.prototype.composedPath = function () { return this.target ? [this.target] : []; };
  Event.NONE = 0; Event.CAPTURING_PHASE = 1; Event.AT_TARGET = 2; Event.BUBBLING_PHASE = 3;
  function CustomEvent(type, init) { init = init || {}; Event.call(this, type, init); this.detail = init.detail === undefined ? null : init.detail; }
  CustomEvent.prototype = Object.create(Event.prototype);
  CustomEvent.prototype.constructor = CustomEvent;
  function UIEvent(type, init) { init = init || {}; Event.call(this, type, init); this.view = init.view || null; this.detail = init.detail || 0; }
  UIEvent.prototype = Object.create(Event.prototype); UIEvent.prototype.constructor = UIEvent;
  function MouseEvent(type, init) { init = init || {}; UIEvent.call(this, type, init); this.clientX = init.clientX || 0; this.clientY = init.clientY || 0; this.pageX = init.pageX || 0; this.pageY = init.pageY || 0; this.screenX = init.screenX || 0; this.screenY = init.screenY || 0; this.button = init.button || 0; this.buttons = init.buttons || 0; this.relatedTarget = init.relatedTarget || null; this.altKey = !!init.altKey; this.ctrlKey = !!init.ctrlKey; this.metaKey = !!init.metaKey; this.shiftKey = !!init.shiftKey; }
  MouseEvent.prototype = Object.create(UIEvent.prototype); MouseEvent.prototype.constructor = MouseEvent;
  function KeyboardEvent(type, init) { init = init || {}; UIEvent.call(this, type, init); this.key = init.key || ''; this.code = init.code || ''; this.keyCode = init.keyCode || 0; this.which = init.which || this.keyCode; this.altKey = !!init.altKey; this.ctrlKey = !!init.ctrlKey; this.metaKey = !!init.metaKey; this.shiftKey = !!init.shiftKey; this.repeat = !!init.repeat; }
  KeyboardEvent.prototype = Object.create(UIEvent.prototype); KeyboardEvent.prototype.constructor = KeyboardEvent;
  function FocusEvent(type, init) { init = init || {}; UIEvent.call(this, type, init); this.relatedTarget = init.relatedTarget || null; }
  FocusEvent.prototype = Object.create(UIEvent.prototype); FocusEvent.prototype.constructor = FocusEvent;
  function InputEvent(type, init) { init = init || {}; UIEvent.call(this, type, init); this.data = init.data === undefined ? null : init.data; this.inputType = init.inputType || ''; this.isComposing = !!init.isComposing; }
  InputEvent.prototype = Object.create(UIEvent.prototype); InputEvent.prototype.constructor = InputEvent;
  function ErrorEvent(type, init) { init = init || {}; Event.call(this, type, init); this.message = init.message || ''; this.filename = init.filename || ''; this.lineno = init.lineno || 0; this.colno = init.colno || 0; this.error = init.error === undefined ? null : init.error; }
  ErrorEvent.prototype = Object.create(Event.prototype); ErrorEvent.prototype.constructor = ErrorEvent;
  function ProgressEvent(type, init) { init = init || {}; Event.call(this, type, init); this.lengthComputable = !!init.lengthComputable; this.loaded = init.loaded || 0; this.total = init.total || 0; }
  ProgressEvent.prototype = Object.create(Event.prototype); ProgressEvent.prototype.constructor = ProgressEvent;
  function PopStateEvent(type, init) { init = init || {}; Event.call(this, type, init); this.state = init.state === undefined ? null : init.state; }
  PopStateEvent.prototype = Object.create(Event.prototype); PopStateEvent.prototype.constructor = PopStateEvent;
  function HashChangeEvent(type, init) { init = init || {}; Event.call(this, type, init); this.oldURL = init.oldURL || ''; this.newURL = init.newURL || ''; }
  HashChangeEvent.prototype = Object.create(Event.prototype); HashChangeEvent.prototype.constructor = HashChangeEvent;
  function MessageEvent(type, init) { init = init || {}; Event.call(this, type, init); this.data = init.data === undefined ? null : init.data; this.origin = init.origin || ''; this.lastEventId = init.lastEventId || ''; this.source = init.source || null; this.ports = init.ports || []; }
  MessageEvent.prototype = Object.create(Event.prototype); MessageEvent.prototype.constructor = MessageEvent;
  function PromiseRejectionEvent(type, init) { init = init || {}; Event.call(this, type, init); this.promise = init.promise; this.reason = init.reason; }
  PromiseRejectionEvent.prototype = Object.create(Event.prototype); PromiseRejectionEvent.prototype.constructor = PromiseRejectionEvent;
  globalThis.Event = Event;
  globalThis.CustomEvent = CustomEvent;
  globalThis.UIEvent = UIEvent;
  globalThis.MouseEvent = MouseEvent;
  globalThis.KeyboardEvent = KeyboardEvent;
  globalThis.FocusEvent = FocusEvent;
  globalThis.InputEvent = InputEvent;
  globalThis.ErrorEvent = ErrorEvent;
  globalThis.ProgressEvent = ProgressEvent;
  globalThis.PopStateEvent = PopStateEvent;
  globalThis.HashChangeEvent = HashChangeEvent;
  globalThis.MessageEvent = MessageEvent;
  globalThis.PromiseRejectionEvent = PromiseRejectionEvent;

  globalThis.CSSStyleDeclaration = function CSSStyleDeclaration() {};
  globalThis.__dixieMakeStyle = function () {
    var s = new CSSStyleDeclaration();
    s.setProperty = function (k, v) { this[k] = String(v); };
    s.getPropertyValue = function (k) { return this[k] == null ? '' : String(this[k]); };
    s.removeProperty = function (k) { var v = this[k] == null ? '' : String(this[k]); delete this[k]; return v; };
    s.cssText = '';
    return s;
  };
  globalThis.__dixieMakeClassList = function (el) {
    var tokens = function () { return String(el.getAttribute('class') || '').split(/\s+/).filter(Boolean); };
    var write = function (a) { el.setAttribute('class', a.join(' ')); };
    var api = {
      contains: function (c) { return tokens().indexOf(String(c)) >= 0; },
      add: function () { var a = tokens(); for (var i = 0; i < arguments.length; i++) { var c = String(arguments[i]); if (a.indexOf(c) < 0) a.push(c); } write(a); },
      remove: function () { var drop = Array.prototype.map.call(arguments, String); write(tokens().filter(function (x) { return drop.indexOf(x) < 0; })); },
      toggle: function (c, force) { var has = api.contains(c); var want = force === undefined ? !has : !!force; if (want && !has) api.add(c); else if (!want && has) api.remove(c); return want; },
      replace: function (oldC, newC) { var a = tokens(); var i = a.indexOf(String(oldC)); if (i < 0) return false; a[i] = String(newC); write(a); return true; },
      item: function (i) { var a = tokens(); return i >= 0 && i < a.length ? a[i] : null; },
      toString: function () { return tokens().join(' '); }
    };
    Object.defineProperty(api, 'length', { get: function () { return tokens().length; } });
    Object.defineProperty(api, 'value', { get: function () { return tokens().join(' '); }, set: function (v) { el.setAttribute('class', String(v)); } });
    return api;
  };
  globalThis.__dixieMakeDataset = function (el) {
    var out = {};
    var attrs = el.__dixieAttrNames ? el.__dixieAttrNames() : [];
    attrs.forEach(function (name) {
      if (name.indexOf('data-') === 0) {
        var key = name.slice(5).replace(/-([a-z])/g, function (m, c) { return c.toUpperCase(); });
        out[key] = el.getAttribute(name);
      }
    });
    return out;
  };
  globalThis.__dixieMakeRect = function () {
    return { x: 0, y: 0, width: 0, height: 0, top: 0, left: 0, right: 0, bottom: 0, toJSON: function () { return { x: 0, y: 0, width: 0, height: 0, top: 0, left: 0, right: 0, bottom: 0 }; } };
  };

  globalThis.__dixieMakeEvent = function (type, target, key) {
    var ev = new Event(type, { bubbles: true, cancelable: true });
    if (key !== undefined) ev.key = key;
    ev.target = target;
    ev.currentTarget = target;
    return ev;
  };

  function MutationObserver(cb) { this._cb = cb; this._targets = []; }
  MutationObserver.prototype.observe = function (t) { this._targets.push(t); };
  MutationObserver.prototype.disconnect = function () { this._targets = []; };
  MutationObserver.prototype.takeRecords = function () { return []; };
  globalThis.MutationObserver = MutationObserver;

  function AbortSignal() { this.aborted = false; this.reason = undefined; this._listeners = []; }
  AbortSignal.prototype.addEventListener = function (type, cb) { if (type === 'abort') this._listeners.push(cb); };
  AbortSignal.prototype.removeEventListener = function (type, cb) { var i = this._listeners.indexOf(cb); if (i >= 0) this._listeners.splice(i, 1); };
  AbortSignal.prototype.throwIfAborted = function () { if (this.aborted) throw this.reason; };
  AbortSignal.abort = function (reason) { var s = new AbortSignal(); s.aborted = true; s.reason = reason === undefined ? new Error('The operation was aborted.') : reason; return s; };
  function AbortController() { this.signal = new AbortSignal(); }
  AbortController.prototype.abort = function (reason) {
    var s = this.signal;
    if (s.aborted) return;
    s.aborted = true; s.reason = reason === undefined ? new Error('The operation was aborted.') : reason;
    s._listeners.slice().forEach(function (cb) { try { cb({ type: 'abort', target: s }); } catch (e) {} });
  };
  globalThis.AbortSignal = AbortSignal;
  globalThis.AbortController = AbortController;

  globalThis.structuredClone = function (value) {
    if (value === undefined) return undefined;
    try { return JSON.parse(JSON.stringify(value)); } catch (e) { return value; }
  };
})();

// ---------------------------------------------------------------------------
// crypto: Web Crypto subset backed by OS entropy (/dev/urandom via the
// Rust binding). No Math.random fallback: if the OS source is unavailable,
// both methods throw NotSupportedError.
// ---------------------------------------------------------------------------
(function () {
  var integerTypedArrays = {
    Int8Array: 1, Uint8Array: 1, Uint8ClampedArray: 1,
    Int16Array: 1, Uint16Array: 1,
    Int32Array: 1, Uint32Array: 1,
    BigInt64Array: 1, BigUint64Array: 1
  };
  function domError(name, message, code) {
    var e = new Error(message);
    e.name = name;
    e.code = code === undefined ? 0 : code;
    return e;
  }
  function secureBytes(n) {
    var ab = globalThis.__dixieSecureRandom(n);
    if (!ab) throw domError('NotSupportedError', 'The secure random source is unavailable.', 9);
    return new Uint8Array(ab);
  }
  function isIntegerTypedArray(arr) {
    if (!arr || typeof ArrayBuffer === 'undefined' || !ArrayBuffer.isView(arr)) return false;
    var tag = Object.prototype.toString.call(arr);
    if (tag === '[object DataView]') return false;
    var m = /^\[object (\w+)\]$/.exec(tag);
    if (m && integerTypedArrays[m[1]] === 1) return true;
    var ctor = arr.constructor;
    return !!(ctor && typeof ctor.name === 'string' && integerTypedArrays[ctor.name] === 1);
  }
  var c = {};
  c.getRandomValues = function (arr) {
    if (!isIntegerTypedArray(arr)) {
      throw new TypeError("Failed to execute 'getRandomValues' on 'Crypto': parameter 1 is not an integer TypedArray");
    }
    var len = arr.byteLength;
    if (len > 65536) {
      throw domError('QuotaExceededError', 'The requested byte length exceeds the 65536-byte quota.', 22);
    }
    if (len === 0) return arr;
    var src = secureBytes(len);
    var dst = new Uint8Array(arr.buffer, arr.byteOffset, len);
    for (var i = 0; i < len; i++) dst[i] = src[i];
    return arr;
  };
  c.randomUUID = function () {
    var b = secureBytes(16);
    // RFC 4122 / Web Crypto version 4 and variant 10xx bits.
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    var hex = '';
    for (var i = 0; i < 16; i++) {
      var h = b[i].toString(16);
      hex += h.length < 2 ? '0' + h : h;
    }
    return hex.slice(0, 8) + '-' + hex.slice(8, 12) + '-' + hex.slice(12, 16) + '-' + hex.slice(16, 20) + '-' + hex.slice(20);
  };
  globalThis.crypto = c;
})();

// ---------------------------------------------------------------------------
// storage helpers: length/key for localStorage.
// ---------------------------------------------------------------------------
(function () {
  var base = globalThis.localStorage;
  if (base) {
    base.length = 0;
    base.key = function () { return null; };
    Object.defineProperty(base, 'length', { get: function () { return 0; } });
  }
})();

// ---------------------------------------------------------------------------
// navigator/screen/history/window geometry defaults.
// ---------------------------------------------------------------------------
(function () {
  var nav = globalThis.navigator || (globalThis.navigator = {});
  var ua = nav.userAgent || 'Dixie/1.0 (Rust; QuickJS)';
  if (!nav.userAgent) nav.userAgent = ua;
  nav.appName = nav.appName || 'Netscape';
  nav.appVersion = nav.appVersion || ua;
  nav.vendor = nav.vendor || 'Dixie';
  nav.language = nav.language || 'en-US';
  nav.languages = nav.languages || ['en-US', 'en'];
  nav.platform = nav.platform || 'MacIntel';
  nav.product = nav.product || 'Gecko';
  nav.cookieEnabled = nav.cookieEnabled !== undefined ? nav.cookieEnabled : true;
  nav.onLine = nav.onLine !== undefined ? nav.onLine : true;
  nav.hardwareConcurrency = nav.hardwareConcurrency || 4;
  nav.deviceMemory = nav.deviceMemory || 8;
  nav.maxTouchPoints = nav.maxTouchPoints || 0;
  nav.webdriver = false;
  nav.plugins = nav.plugins || [];
  nav.mimeTypes = nav.mimeTypes || [];

  globalThis.screen = {
    width: 1280, height: 720, availWidth: 1280, availHeight: 720,
    colorDepth: 24, pixelDepth: 24, orientation: { type: 'landscape-primary', angle: 0 }
  };
  if (!globalThis.history) {
    var h = { length: 1, state: null, scrollRestoration: 'auto',
      pushState: function (state, title, url) { this.state = state; if (url !== undefined) { try { globalThis.location.href = new URL(String(url), globalThis.location.href).href; } catch (e) {} } },
      replaceState: function (state, title, url) { this.state = state; if (url !== undefined) { try { globalThis.location.href = new URL(String(url), globalThis.location.href).href; } catch (e) {} } },
      back: function () {}, forward: function () {}, go: function () {} };
    globalThis.history = h;
  }
  var s = globalThis;
  s.innerWidth = s.innerWidth || 1280;
  s.innerHeight = s.innerHeight || 720;
  s.outerWidth = s.outerWidth || 1280;
  s.outerHeight = s.outerHeight || 720;
  s.devicePixelRatio = s.devicePixelRatio || 1;
  s.screenX = s.screenX || 0;
  s.screenY = s.screenY || 0;
  s.scrollX = s.scrollX || 0;
  s.scrollY = s.scrollY || 0;
  s.pageXOffset = s.pageXOffset || 0;
  s.pageYOffset = s.pageYOffset || 0;
  s.scrollTo = s.scrollTo || function () {};
  s.scrollBy = s.scrollBy || function () {};
  s.alert = s.alert || function () {};
  s.confirm = s.confirm || function () { return false; };
  s.prompt = s.prompt || function () { return null; };
  s.open = s.open || function () { return null; };
  s.close = s.close || function () {};
  s.focus = s.focus || function () {};
  s.blur = s.blur || function () {};
  s.getSelection = s.getSelection || function () { return { rangeCount: 0, toString: function () { return ''; } }; };
  try { if (typeof document !== 'undefined' && typeof Document !== 'undefined') Object.setPrototypeOf(document, Document.prototype); } catch (e) {}
})();
