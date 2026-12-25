(function () {
  var N = globalThis.__native || {};
  var core = globalThis.__shimCore || {};
  var parseJson = core.parseJson;
  var bytesToString = core.bytesToString;
  var stringToBytes = core.stringToBytes;
  var bytesToHex = core.bytesToHex;
  var hexToBytes = core.hexToBytes;
  var toByteArray = core.toByteArray;
  var toUnsignedArray = core.toUnsignedArray;
  var isByteSequence = core.isByteSequence;
  var SymmetricCrypto = core.SymmetricCrypto;
  var JsElement = core.JsElement;
  var JsElements = core.JsElements;
  var StrResponse = core.StrResponse;
  var HttpConn = core.HttpConn;
  var request = core.request;
  var errorText = core.errorText;
  var normalizeHeaders = core.normalizeHeaders;
  var browserCall = core.browserCall;
  var HashMap = core.HashMap;
  var ArrayList = core.ArrayList;
  function JavaUrl(url) { this.__url = String(url || ''); }
  JavaUrl.prototype.openConnection = function () { return new JavaConn(this.__url); };
  JavaUrl.prototype.openStream = function () { return new JavaConn(this.__url).getInputStream(); };
  JavaUrl.prototype.toString = function () { return this.__url; };
  JavaUrl.prototype.getProtocol = function () { var m = /^([a-z][a-z0-9+.-]*):/i.exec(this.__url); return m ? m[1].toLowerCase() : ''; };
  JavaUrl.prototype.getHost = function () { var m = /^[a-z][a-z0-9+.-]*:\/\/(?:[^@\/]*@)?([^:\/?#]+)/i.exec(this.__url); return m ? m[1] : ''; };
  JavaUrl.prototype.getPort = function () { var m = /^[a-z][a-z0-9+.-]*:\/\/(?:[^@\/]*@)?(?:\[[^\]]+\]|[^:\/?#]+):(\d+)/i.exec(this.__url); return m ? Number(m[1]) : -1; };
  JavaUrl.prototype.getDefaultPort = function () { return this.getProtocol() === 'https' ? 443 : 80; };
  JavaUrl.prototype.getPath = function () { var m = /^[a-z][a-z0-9+.-]*:\/\/[^\/?#]*([^?#]*)/i.exec(this.__url); return m && m[1] ? m[1] : ''; };
  JavaUrl.prototype.getFile = function () { var m = /^[a-z][a-z0-9+.-]*:\/\/[^/?#]*([^#]*)/i.exec(this.__url); return m && m[1] ? m[1] : ''; };
  JavaUrl.prototype.getQuery = function () { var i = this.__url.indexOf('?'); if (i < 0) return null; var q = this.__url.substring(i + 1); var h = q.indexOf('#'); return h >= 0 ? q.substring(0, h) : q; };
  JavaUrl.prototype.getRef = function () { var i = this.__url.indexOf('#'); return i < 0 ? null : this.__url.substring(i + 1); };

  function JavaConn(url) {
    HttpConn.call(this, url);
    this.__headers = {};
    this.__body = '';
    this.__method = 'GET';
    this.__out = new ByteArrayOutputStream();
  }
  JavaConn.prototype = Object.create(HttpConn.prototype);
  JavaConn.prototype.setRequestMethod = function (m) { this.__method = String(m).toUpperCase(); return this; };
  JavaConn.prototype.setRequestProperty = function (k, v) { this.__headers[String(k)] = String(v); return this; };
  JavaConn.prototype.setDoOutput = function (flag) { this.__doOutput = !!flag; return this; };
  JavaConn.prototype.setConnectTimeout = function () { return this; };
  JavaConn.prototype.setReadTimeout = function () { return this; };
  JavaConn.prototype.getOutputStream = function () { return this.__out; };
  JavaConn.prototype.getResponseCode = function () { return this.execute().code(); };
  JavaConn.prototype.getHeaderField = function (name) { return this.execute().header(name); };
  JavaConn.prototype.getInputStream = function () {
    var body = this.__body;
    if (this.__out && this.__out.__size() > 0) body = this.__out.__text();
    var resp = new StrResponse(request(this.__method, this.__url, body, this.__headers));
    return new JavaInputStream(stringToBytes(resp.body()));
  };

  function ByteArrayOutputStream() { this.__bytes = []; }
  ByteArrayOutputStream.prototype.write = function (data) {
    if (Array.isArray(data)) {
      for (var i = 0; i < data.length; i++) this.__bytes.push(Number(data[i]) & 255);
    } else if (typeof data === 'string') {
      var bytes = stringToBytes(data);
      for (var j = 0; j < bytes.length; j++) this.__bytes.push(bytes[j]);
    }
    return this;
  };
  ByteArrayOutputStream.prototype.writeBytes = function (data) { return this.write(data); };
  ByteArrayOutputStream.prototype.toByteArray = function () { return this.__bytes.slice(); };
  ByteArrayOutputStream.prototype.toString = function () { return bytesToString(this.__bytes); };
  ByteArrayOutputStream.prototype.__size = function () { return this.__bytes.length; };
  ByteArrayOutputStream.prototype.__text = function () { return bytesToString(this.__bytes); };

  function JavaByteArrayInputStream(bytes) { this.__bytes = bytes || []; this.__text = bytesToString(this.__bytes); }
  JavaByteArrayInputStream.prototype.read = function () { return -1; };
  JavaByteArrayInputStream.prototype.close = function () {};

  function JavaInputStream(bytes) { this.__bytes = bytes || []; this.__text = bytesToString(this.__bytes); }
  JavaInputStream.prototype.close = function () {};

  function InputStreamReader(stream) { this.__text = stream && stream.__text != null ? stream.__text : String(stream || ''); }
  function BufferedReader(reader) {
    this.__lines = String(reader && reader.__text != null ? reader.__text : '').split(/\r\n|\r|\n/);
    this.__idx = 0;
  }
  BufferedReader.prototype.readLine = function () {
    if (this.__idx >= this.__lines.length) return null;
    return this.__lines[this.__idx++];
  };
  BufferedReader.prototype.close = function () {};

  function JavaString(value) {
    if (!(this instanceof JavaString)) return String(value == null ? '' : value);
    if (value && typeof value === 'object' && typeof value.length === 'number' && !(value instanceof JavaString)) {
      this.__s = bytesToString(value);
    } else {
      this.__s = String(value == null ? '' : value);
    }
  }
  JavaString.prototype.toString = function () { return this.__s; };
  JavaString.prototype.getValue = function () { return this.__s; };
  JavaString.prototype.getBytes = function (charset) {
    if (charset) return parseJson(N.strToBytes(this.__s, String(charset)), []);
    return stringToBytes(this.__s);
  };
  JavaString.prototype.length = function () { return this.__s.length; };

  function JavaRandom() {}
  JavaRandom.prototype.nextInt = function (n) { return Math.floor(Math.random() * (Number(n) || 1)); };
  JavaRandom.prototype.nextDouble = function () { return Math.random(); };

  function JavaMac() { this.__alg = 'HmacSHA256'; this.__key = []; }
  JavaMac.getInstance = function (alg) { var m = new JavaMac(); m.__alg = String(alg || 'HmacSHA256'); return m; };
  JavaMac.prototype.init = function (key) {
    this.__key = (key && key.__bytes) ? key.__bytes : toUnsignedArray(key);
  };
  JavaMac.prototype.doFinal = function (msg) {
    var bytes = (msg && msg.__bytes) ? msg.__bytes : toUnsignedArray(msg);
    var raw = N.hmacBytes(this.__alg, JSON.stringify(this.__key), JSON.stringify(bytes));
    var out = parseJson(raw, []);
    return out.map(function (b) { return (Number(b) & 255); });
  };
  function SecretKeySpec(bytes, alg) { this.__bytes = toUnsignedArray(bytes); this.__alg = String(alg || ''); }
  SecretKeySpec.prototype.getAlgorithm = function () { return this.__alg; };

  function JavaStringBuilder(value) {
    this.__s = String(value == null ? '' : value);
  }
  JavaStringBuilder.prototype.append = function (value) {
    this.__s += String(value == null ? '' : value);
    return this;
  };
  JavaStringBuilder.prototype.insert = function (index, value) {
    var i = Math.max(0, Math.min(this.__s.length, Number(index) || 0));
    this.__s = this.__s.slice(0, i) + String(value == null ? '' : value) + this.__s.slice(i);
    return this;
  };
  JavaStringBuilder.prototype.delete = function (start, end) {
    var a = Math.max(0, Number(start) || 0), b = end == null ? this.__s.length : Math.max(a, Number(end) || 0);
    this.__s = this.__s.slice(0, a) + this.__s.slice(b);
    return this;
  };
  JavaStringBuilder.prototype.deleteCharAt = function (index) { return this.delete(index, (Number(index) || 0) + 1); };
  JavaStringBuilder.prototype.replace = function (start, end, value) {
    var a = Math.max(0, Number(start) || 0), b = Math.max(a, Number(end) || 0);
    this.__s = this.__s.slice(0, a) + String(value == null ? '' : value) + this.__s.slice(b);
    return this;
  };
  JavaStringBuilder.prototype.reverse = function () {
    this.__s = this.__s.split('').reverse().join('');
    return this;
  };
  JavaStringBuilder.prototype.setLength = function (len) {
    var n = Math.max(0, Number(len) || 0);
    this.__s = this.__s.slice(0, n) + (new Array(Math.max(0, n - this.__s.length) + 1).join('\u0000'));
    return this;
  };
  JavaStringBuilder.prototype.length = function () { return this.__s.length; };
  JavaStringBuilder.prototype.charAt = function (i) { return this.__s.charAt(Number(i) || 0); };
  JavaStringBuilder.prototype.substring = function (a, b) { return this.__s.substring(Number(a) || 0, b == null ? this.__s.length : Number(b)); };
  JavaStringBuilder.prototype.indexOf = function (s) { return this.__s.indexOf(String(s)); };
  JavaStringBuilder.prototype.toString = function () { return this.__s; };
  JavaStringBuilder.prototype.__toOutput = function () { return this.__s; };

  function JavaDate(value) {
    this.__ms = value == null ? Date.now() : Number(value);
  }
  JavaDate.prototype.getTime = function () { return this.__ms; };
  JavaDate.prototype.valueOf = function () { return this.__ms; };
  JavaDate.prototype.toString = function () { return new Date(this.__ms).toString(); };

  function IvParameterSpec(bytes) { this.__bytes = toUnsignedArray(bytes); }
  IvParameterSpec.prototype.getIV = function () { return this.__bytes.slice(); };

  function JavaCipher() {
    this.__transformation = '';
    this.__mode = 1;
    this.__key = '';
    this.__iv = '';
  }
  JavaCipher.ENCRYPT_MODE = 1;
  JavaCipher.DECRYPT_MODE = 2;
  JavaCipher.getInstance = function (transformation) {
    var cipher = new JavaCipher();
    cipher.__transformation = String(transformation == null ? '' : transformation);
    return cipher;
  };
  JavaCipher.prototype.init = function (mode, key, iv) {
    this.__mode = Number(mode) === 2 ? 2 : 1;
    this.__key = (key && key.__bytes) ? key.__bytes : key;
    this.__iv = (iv && (iv.__bytes || iv.__iv)) ? (iv.__bytes || iv.__iv) : (iv == null ? '' : iv);
    return this;
  };
  JavaCipher.prototype.doFinal = function (data) {
    var crypto = new SymmetricCrypto(this.__transformation, this.__key, this.__iv);
    if (this.__mode === JavaCipher.ENCRYPT_MODE) {
      var input = isByteSequence(data) ? toByteArray(data) : String(data == null ? '' : data);
      return crypto.encrypt(input);
    }
    return crypto.decrypt(data);
  };

  function javaHttpGet(url, headers) {
    return new StrResponse(request('GET', String(url), '', headers || {}));
  }
  function JavaImporter() {
    var out = {};
    for (var i = 0; i < arguments.length; i++) {
      var source = arguments[i];
      if (!source) continue;
      if (source.__className) {
        out[source.__className] = source;
        continue;
      }
      for (var k in source) {
        if (Object.prototype.hasOwnProperty.call(source, k)) out[k] = source[k];
      }
    }
    return out;
  }
  function javaCacheGet(key) {
    var value = N.cacheGet(String(key));
    return value === undefined ? null : value;
  }
  var currentContent = null;
  var currentContentBase = null;
  function unsupportedJava(name) {
    throw new Error('java.' + name + ' is not supported by rule-rt (host filesystem/archive/font capability required)');
  }
  function base64DecodeBytesWithFlags(text, flags) {
    var s = String(text == null ? '' : text);
    var f = Number(flags) || 0;
    if (f & 8) {
      s = s.replace(/-/g, '+').replace(/_/g, '/');
    }
    s = s.replace(/\s+/g, '');
    return parseJson(N.base64DecodeBytes(s), []);
  }
  function base64EncodeWithFlags(text, flags) {
    var out = String(N.base64Encode(String(text == null ? '' : text)));
    if (flags === undefined || flags === null) return out;
    var f = Number(flags) || 0;
    if (f & 8) {
      out = out.replace(/\+/g, '-').replace(/\//g, '_');
    }
    if (f & 1) {
      out = out.replace(/=+$/g, '');
    }
    return out;
  }
  function urlEncodeComponent(text, charset) {
    var s = String(text == null ? '' : text);
    var bytes;
    if (charset) {
      bytes = parseJson(N.strToBytes(s, String(charset)), []);
    } else {
      bytes = stringToBytes(s);
    }
    var out = '';
    for (var i = 0; i < bytes.length; i++) {
      var b = Number(bytes[i]) & 255;
      var ch = String.fromCharCode(b);
      if ((b >= 48 && b <= 57) || (b >= 65 && b <= 90) || (b >= 97 && b <= 122) ||
          ch === '*' || ch === '-' || ch === '.' || ch === '_') {
        out += ch;
      } else if (b === 32) {
        out += '+';
      } else {
        out += '%' + (b < 16 ? '0' : '') + b.toString(16).toUpperCase();
      }
    }
    return out;
  }
  var java = {
    ajax: function (url, options) {
      var method = 'GET', body = '', headers = {};
      var target = Array.isArray(url) ? String(url[0]) : String(url);
      if (options && typeof options === 'object') {
        method = String(options.method || 'GET').toUpperCase();
        body = options.body != null ? String(options.body) : '';
        if (options.headers) headers = options.headers;
      }
      try {
        return request(method, target, body, headers).body;
      } catch (e) {
        return errorText(e);
      }
    },
    ajaxAll: function (urlList) {
      var arr = urlList || [], out = [];
      for (var i = 0; i < arr.length; i++) {
        try {
          out.push(new StrResponse(request('GET', String(arr[i]), '', {})));
        } catch (e) {
          out.push(new StrResponse({ ok: false, body: errorText(e), url: String(arr[i]), code: 500, headers: {} }));
        }
      }
      return out;
    },
    ajaxTestAll: function (urlList) {
      var arr = urlList || [], out = [];
      for (var i = 0; i < arr.length; i++) {
        try { out.push(new StrResponse(request('GET', String(arr[i]), '', {}))); }
        catch (e) { out.push(new StrResponse({ ok: true, body: '', url: String(arr[i]), code: 500, headers: { error: String(e) } })); }
      }
      return out;
    },
    get: function (key, headers) {
      if (arguments.length > 1) return javaHttpGet(key, headers);
      return javaCacheGet(key);
    },
    post: function (url, body, headers) {
      return new StrResponse(request('POST', String(url), body == null ? '' : String(body), headers || {}));
    },
    head: function (url, headers) {
      return new StrResponse(request('HEAD', String(url), '', headers || {}));
    },
    connect: function (url, header) {
      try {
        return new StrResponse(request('GET', String(url), '', header || {}));
      } catch (e) {
        return new StrResponse({ ok: false, body: errorText(e), url: String(url), code: 200, headers: {} });
      }
    },
    setContent: function (content, baseUrl) {
      currentContent = content === undefined || content === null ? null : String(content);
      currentContentBase = baseUrl === undefined || baseUrl === null ? null : String(baseUrl);
      return java;
    },
    getString: function (rule, content) {
      if (arguments.length > 1 && content !== undefined && content !== null) {
        return String(N.getStringIn(String(rule), String(content)) || '');
      }
      if (arguments.length < 2 && currentContent !== null) {
        return String(N.getStringIn(String(rule), currentContent) || '');
      }
      return String(N.getString(String(rule)) || '');
    },
    getStringList: function (rule, content) {
      if (arguments.length > 1 && content !== undefined && content !== null) {
        return parseJson(N.getStringListIn(String(rule), String(content)), []);
      }
      if (arguments.length < 2 && currentContent !== null) {
        return parseJson(N.getStringListIn(String(rule), currentContent), []);
      }
      return parseJson(N.getStringList(String(rule)), []);
    },
    getElement: function (rule, content) {
      if (arguments.length > 1 && content !== undefined && content !== null) {
        return new JsElements(parseJson(N.getElementsIn(String(rule), String(content)), []));
      }
      if (arguments.length < 2 && currentContent !== null) {
        return new JsElements(parseJson(N.getElementsIn(String(rule), currentContent), []));
      }
      return new JsElements(parseJson(N.getElements(String(rule)), []));
    },
    getElements: function (rule, content) {
      if (arguments.length > 1 && content !== undefined && content !== null) {
        return new JsElements(parseJson(N.getElementsIn(String(rule), String(content)), []));
      }
      if (arguments.length < 2 && currentContent !== null) {
        return new JsElements(parseJson(N.getElementsIn(String(rule), currentContent), []));
      }
      return new JsElements(parseJson(N.getElements(String(rule)), []));
    },
    put: function (k, v) { N.cacheSet(String(k), String(v == null ? '' : v)); return true; },
    log: function (msg) { N.log(String(msg)); },
    toast: function () {},
    longToast: function () {},
    sleep: function (ms) { N.sleep(Number(ms) || 0); },
    md5Encode: function (s) { return N.md5(String(s)); },
    md5Encode16: function (s) { return N.md5_16(String(s)); },
    md5EncodeToHex: function (s) { return N.md5(String(s)); },
    sha1: function (s) { return N.sha1(String(s)); },
    sha256: function (s) { return N.sha256(String(s)); },
    base64Encode: function (s, flags) {
      if (arguments.length > 1) return base64EncodeWithFlags(s, flags);
      return String(N.base64Encode(String(s)));
    },
    base64Decode: function (s, arg) {
      if (arguments.length > 1) {
        if (typeof arg === 'number' || /^[+-]?\d+$/.test(String(arg))) {
          var bytes = base64DecodeBytesWithFlags(String(s), arg);
          return String(N.bytesToStr(JSON.stringify(bytes), 'UTF-8'));
        }
        var bytesCharset = base64DecodeBytesWithFlags(String(s), 0);
        return String(N.bytesToStr(JSON.stringify(bytesCharset), String(arg)));
      }
      return String(N.base64Decode(String(s)));
    },
    base64DecodeToByteArray: function (s, flags) {
      return base64DecodeBytesWithFlags(s, flags === undefined ? 0 : flags);
    },
    hexDecodeToByteArray: function (s) {
      var str = String(s).replace(/[^0-9a-fA-F]/g, ''), bytes = [];
      for (var i = 0; i + 1 < str.length; i += 2) bytes.push(parseInt(str.substring(i, i + 2), 16));
      return bytes;
    },
    digestHex: function (data, algorithm) {
      var d = String(data == null ? '' : data);
      var a = String(algorithm == null ? 'MD5' : algorithm);
      if (/^(md5|sha-?1|sha-?256|sha-?512)$/i.test(d) && !/^(md5|sha-?1|sha-?256|sha-?512)$/i.test(a)) {
        var tmp = d; d = a; a = tmp;
      }
      return String(N.digestHex(a, d));
    },
    digestBase64Str: function (data, algorithm) {
      var hex = java.digestHex(data, algorithm);
      return String(N.base64EncodeBytes(JSON.stringify(hexToBytes(hex))));
    },
    HMacHex: function (data, algorithm, key) {
      var bytes = parseJson(N.hmacBytes(String(algorithm || 'HmacSHA256'), JSON.stringify(stringToBytes(String(key == null ? '' : key))), JSON.stringify(stringToBytes(String(data == null ? '' : data)))), []);
      return bytesToHex(bytes);
    },
    HMacBase64: function (data, algorithm, key) {
      var bytes = parseJson(N.hmacBytes(String(algorithm || 'HmacSHA256'), JSON.stringify(stringToBytes(String(key == null ? '' : key))), JSON.stringify(stringToBytes(String(data == null ? '' : data)))), []);
      return String(N.base64EncodeBytes(JSON.stringify(bytes)));
    },
    encodeURI: function (s, enc) { return urlEncodeComponent(s, enc); },
    decodeURI: function (s) { try { return decodeURIComponent(String(s).replace(/\+/g, ' ')); } catch (e) { return String(s); } },
    utf8ToGbk: function (s) {
      var bytes = parseJson(N.strToBytes(String(s == null ? '' : s), 'UTF-8'), []);
      return String(N.bytesToStr(JSON.stringify(bytes), 'GBK'));
    },
    hexEncodeToString: function (s) {
      var bytes = stringToBytes(String(s)), out = '';
      for (var i = 0; i < bytes.length; i++) out += (bytes[i] < 16 ? '0' : '') + bytes[i].toString(16);
      return out;
    },
    hexDecodeToString: function (s) {
      var str = String(s).replace(/[^0-9a-fA-F]/g, ''), bytes = [];
      for (var i = 0; i + 1 < str.length; i += 2) bytes.push(parseInt(str.substring(i, i + 2), 16));
      return bytesToString(bytes);
    },
    strToBytes: function (s, charset) {
      return parseJson(N.strToBytes(String(s == null ? '' : s), charset ? String(charset) : 'UTF-8'), []);
    },
    bytesToStr: function (b, charset) {
      return String(N.bytesToStr(JSON.stringify(toUnsignedArray(b)), charset ? String(charset) : 'UTF-8'));
    },
    getCookie: function (url, key) {
      var target;
      if (url === undefined || url === null || url === '') {
        try { target = String(source.getKey() || ''); } catch (e) { target = ''; }
      } else {
        target = String(url);
      }
      var cookie = String(N.cookieGet(target) || '');
      if (arguments.length > 1 && key !== undefined && key !== null) {
        var parts = cookie.split(';');
        for (var i = 0; i < parts.length; i++) {
          var part = parts[i].trim();
          var eq = part.indexOf('=');
          if (eq > 0 && part.substring(0, eq).trim() === String(key)) return part.substring(eq + 1).trim();
        }
        return '';
      }
      return cookie;
    },
    setCookie: function (url, cookie) { return N.cookieSet(String(url), String(cookie)); },
    replaceCookie: function (url, cookie) { return N.cookieSet(String(url), String(cookie)); },
    clearCookie: function () { return true; },
    t2s: function (s) { return String(s == null ? '' : s); },
    s2t: function (s) { return String(s == null ? '' : s); },
    getWebViewUA: function () { return 'Mozilla/5.0 (Linux; Android 13; Pixel 6) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/120.0.0.0 Mobile Safari/537.36'; },
    randomUUID: function () {
      return 'xxxxxxxx-xxxx-4xxx-yxxx-xxxxxxxxxxxx'.replace(/[xy]/g, function (c) {
        var r = Math.random() * 16 | 0, v = c === 'x' ? r : (r & 3 | 8);
        return v.toString(16);
      });
    },
    androidId: function () { return 'rule-rt'; },
    toURL: function (url, baseUrl) {
      var u = String(url == null ? '' : url);
      if (baseUrl && !/^[a-z][a-z0-9+.-]*:/i.test(u)) {
        var b = String(baseUrl);
        if (u.indexOf('//') === 0) {
          var proto = b.match(/^[a-z][a-z0-9+.-]*:/i);
          u = (proto ? proto[0] : 'https:') + u;
        } else {
          var origin = b.match(/^[a-z][a-z0-9+.-]*:\/\/[^\/]+/i);
          if (u.charAt(0) === '/') u = (origin ? origin[0] : '') + u;
          else {
            var clean = b.split(/[?#]/)[0];
            u = clean.substring(0, clean.lastIndexOf('/') + 1) + u;
          }
        }
      }
      return new JavaUrl(u);
    },
    htmlFormat: function (str, redirectUrl) {
      var s = String(str == null ? '' : str);
      s = s.replace(/\\r\\n/g, '\n').replace(/\\n/g, '\n').replace(/\\r/g, '\n');
      s = s.replace(/(&nbsp;)+/g, ' ')
        .replace(/(&ensp;|&emsp;)/g, ' ')
        .replace(/(&thinsp;|&zwnj;|&zwj;|\u2009|\u200C|\u200D)/g, '');
      s = s.replace(/<\/?(?:div|p|br|hr|h\d|article|dd|dl)[^>]*>/gi, '\n');
      s = s.replace(/<!--[\s\S]*?-->/g, '');
      s = s.replace(/<img\b[^>]*>/gi, function (tag) {
        var src = '';
        var attrs = ['data-src', 'data-original', 'data-lazy-src', '_src', 'src'];
        for (var i = 0; i < attrs.length && !src; i++) {
          var re = new RegExp('\\b' + attrs[i].replace('-', '\\-') + '\\s*=\\s*([\\\'"])([^\\\'"]*)\\1', 'i');
          var m = re.exec(tag);
          if (m && m[2]) src = m[2];
        }
        if (!src) return '';
        if (redirectUrl) {
          try {
            var base = String(redirectUrl);
            if (!/^[a-z][a-z0-9+.-]*:/i.test(src)) {
              var origin = base.match(/^[a-z][a-z0-9+.-]*:\/\/[^\/]+/i);
              if (src.indexOf('//') === 0) src = (origin ? origin[0].split(':')[0] : 'https') + ':' + src;
              else if (src.charAt(0) === '/') src = (origin ? origin[0] : '') + src;
              else src = base.split(/[?#]/)[0].replace(/[^\/]*$/, '') + src;
            }
          } catch (e) {}
        }
        return '<img src="' + src.replace(/"/g, '&quot;') + '">';
      });
      s = s.replace(/<\/?(?!img\b)[a-zA-Z][^<>]*>/gi, '');
      s = s.replace(/\s*\n+\s*/g, '\n\u3000\u3000')
        .replace(/^[\s\u3000]+/, '')
        .replace(/[\s\u3000]+$/, '');
      return s;
    },
    getFile: function () { unsupportedJava('getFile'); },
    readFile: function () { unsupportedJava('readFile'); },
    readTxtFile: function () { unsupportedJava('readTxtFile'); },
    deleteFile: function () { unsupportedJava('deleteFile'); },
    unzipFile: function () { unsupportedJava('unzipFile'); },
    un7zFile: function () { unsupportedJava('un7zFile'); },
    unrarFile: function () { unsupportedJava('unrarFile'); },
    unArchiveFile: function () { unsupportedJava('unArchiveFile'); },
    getTxtInFolder: function () { unsupportedJava('getTxtInFolder'); },
    getZipStringContent: function () { unsupportedJava('getZipStringContent'); },
    getZipByteArrayContent: function () { unsupportedJava('getZipByteArrayContent'); },
    getRarStringContent: function () { unsupportedJava('getRarStringContent'); },
    getRarByteArrayContent: function () { unsupportedJava('getRarByteArrayContent'); },
    get7zStringContent: function () { unsupportedJava('get7zStringContent'); },
    get7zByteArrayContent: function () { unsupportedJava('get7zByteArrayContent'); },
    queryBase64TTF: function () { unsupportedJava('queryBase64TTF'); },
    queryTTF: function () { unsupportedJava('queryTTF'); },
    replaceFont: function () { unsupportedJava('replaceFont'); },
    downloadFile: function () { unsupportedJava('downloadFile'); },
    importScript: function () { throw new Error('java.importScript is not supported in this build'); },
    refreshExplore: function () {},
    clearCache: function () {},
    webView: function (html, url, js) {
      var target = (url == null ? '' : String(url));
      var inline = (html == null ? '' : String(html));
      if (!target && /^(?:https?:)?\/\//i.test(inline)) { target = inline; inline = ''; }
      var env = browserCall('browserRender', target, inline, js == null ? '' : String(js));
      return String(env.body == null ? '' : env.body);
    },
    webViewGetSource: function (html, url, js, sourceRegex) {
      var body = String(java.webView(html, url, js) || '');
      var m = new RegExp(String(sourceRegex || '')).exec(body);
      if (!m) return '';
      return m.length > 1 ? String(m[1]) : String(m[0]);
    },
    webViewGetOverrideUrl: function (html, url, js, overrideUrlRegex) {
      var env = browserCall('browserRender', (url == null ? '' : String(url)), (html == null ? '' : String(html)), (js == null ? '' : String(js)));
      var m = new RegExp(String(overrideUrlRegex || '')).exec(String(env.url || ''));
      return m ? (m.length > 1 ? String(m[1]) : String(m[0])) : '';
    },
    startBrowser: function (url, title, html) {
      browserCall('browserOpen', (url == null ? '' : String(url)), (title == null ? '' : String(title)), (html == null ? '' : String(html)));
    },
    startBrowserAwait: function (url, title, refetchAfterSuccess, html) {
      var env = browserCall('browserOpen', (url == null ? '' : String(url)), (title == null ? '' : String(title)), (html == null ? '' : String(html)));
      return new StrResponse(env);
    },
    getVerificationCode: function (imageUrl) {
      var env = browserCall('browserVerificationCode', String(imageUrl == null ? '' : imageUrl));
      return String(env.code == null ? '' : env.code);
    },
    timeFormat: function (t) {
      var ms;
      if (t === undefined || t === null || t === '') {
        ms = Date.now();
      } else if (typeof t === 'number' || /^\d+$/.test(String(t).trim())) {
        ms = Number(t);
      } else {
        var parsed = new Date(String(t)).getTime();
        ms = isNaN(parsed) ? Date.now() : parsed;
      }
      var d = new Date(ms);
      function p(n) { return (n < 10 ? '0' : '') + n; }
      return d.getFullYear() + '/' + p(d.getMonth() + 1) + '/' + p(d.getDate()) + ' ' + p(d.getHours()) + ':' + p(d.getMinutes());
    },
    timeFormatUTC: function (t, format, sh) {
      return String(N.timeFormatUTC(Number(t) || 0, String(format == null ? '' : format), sh === undefined ? 8 : Math.trunc(Number(sh) || 0)));
    },
    toNumChapter: function (s) {
      if (s === null || s === undefined) return null;
      return String(N.toNumChapter(String(s)));
    },
    createSymmetricCrypto: function (transformation, key, iv) {
      return new SymmetricCrypto(transformation, key, iv);
    },
    aesEncodeToBase64String: function (data, key, transformation, iv) {
      return new SymmetricCrypto(transformation, key, iv).encryptBase64(data);
    },
    aesEncodeToString: function (data, key, transformation, iv) {
      return new SymmetricCrypto(transformation, key, iv).encryptHex(data);
    },
    aesBase64DecodeToString: function (data, key, transformation, iv) {
      return new SymmetricCrypto(transformation, key, iv).decryptStr(data);
    },
    aesDecodeToString: function (data, key, transformation, iv) {
      return new SymmetricCrypto(transformation, key, iv).decryptStr(data);
    },
    aesDecodeArgsBase64Str: function (data, key, mode, padding, iv) {
      var keyBytes = parseJson(N.base64DecodeBytes(String(key == null ? '' : key)), []);
      var ivBytes = parseJson(N.base64DecodeBytes(String(iv == null ? '' : iv)), []);
      return new SymmetricCrypto('AES/' + String(mode) + '/' + String(padding), keyBytes, ivBytes).decryptStr(data);
    },
    aesEncodeArgsBase64Str: function (data, key, mode, padding, iv) {
      return new SymmetricCrypto('AES/' + String(mode) + '/' + String(padding), key, iv).encryptBase64(data);
    },
    tripleDESDecodeStr: function (data, key, mode, padding, iv) {
      return new SymmetricCrypto('DESede/' + String(mode) + '/' + String(padding), key, iv).decryptStr(data);
    },
    tripleDESDecodeArgsBase64Str: function (data, key, mode, padding, iv) {
      var keyBytes = parseJson(N.base64DecodeBytes(String(key == null ? '' : key)), []);
      return new SymmetricCrypto('DESede/' + String(mode) + '/' + String(padding), keyBytes, stringToBytes(String(iv == null ? '' : iv))).decryptStr(data);
    },
    tripleDESEncodeBase64Str: function (data, key, mode, padding, iv) {
      return new SymmetricCrypto('DESede/' + String(mode) + '/' + String(padding), key, iv).encryptBase64(data);
    },
    tripleDESEncodeArgsBase64Str: function (data, key, mode, padding, iv) {
      var keyBytes = parseJson(N.base64DecodeBytes(String(key == null ? '' : key)), []);
      return new SymmetricCrypto('DESede/' + String(mode) + '/' + String(padding), keyBytes, stringToBytes(String(iv == null ? '' : iv))).encryptBase64(data);
    },
    createAsymmetricCrypto: function () {
      throw new Error('java.createAsymmetricCrypto is not supported in this build');
    }
  };
  java.hmacHex = java.HMacHex;
  java.hmacBase64 = java.HMacBase64;
  java.desEncodeToBase64String = java.aesEncodeToBase64String;
  java.desEncodeToString = java.aesEncodeToString;
  java.desBase64DecodeToString = java.aesBase64DecodeToString;
  java.desDecodeToString = java.aesDecodeToString;
  java.desBase64DecodeToByteArray = function (data, key, transformation, iv) {
    return new SymmetricCrypto(transformation, key, iv).decrypt(data);
  };
  java.aesEncodeToByteArray = function (data, key, transformation, iv) {
    return new SymmetricCrypto(transformation, key, iv).encrypt(data);
  };
  java.aesBase64DecodeToByteArray = function (data, key, transformation, iv) {
    return new SymmetricCrypto(transformation, key, iv).decrypt(data);
  };
  java.aesEncodeToBase64ByteArray = function (data, key, transformation, iv) {
    return parseJson(N.base64DecodeBytes(new SymmetricCrypto(transformation, key, iv).encryptBase64(data)), []);
  };
  // java.get is overloaded: 2+ args => HTTP GET, 1 arg => cache.
  java.lang = {
    String: JavaString,
    StringBuilder: JavaStringBuilder,
    StringBuffer: JavaStringBuilder,
    Thread: { sleep: function (ms) { N.sleep(Number(ms) || 0); } },
    Integer: {
      parseInt: function (s, radix) { var n = parseInt(String(s), radix ? Number(radix) : 10); return isNaN(n) ? null : n; },
      valueOf: function (v) { return Number(v) || 0; },
      toString: function (v, radix) { return (Number(v) || 0).toString(radix ? Number(radix) : 10); },
      toHexString: function (v) { return (Number(v) >>> 0).toString(16); },
      MAX_VALUE: 2147483647,
      MIN_VALUE: -2147483648
    },
    Long: {
      parseLong: function (s) { var n = Number(String(s)); return isNaN(n) ? null : Math.trunc(n); },
      valueOf: function (v) { return Math.trunc(Number(v) || 0); },
      toString: function (v) { return String(Math.trunc(Number(v) || 0)); },
      MAX_VALUE: 9007199254740991,
      MIN_VALUE: -9007199254740991
    },
    Double: { parseDouble: function (s) { var n = Number(String(s)); return isNaN(n) ? null : n; }, valueOf: function (v) { return Number(v) || 0; } },
    Boolean: { parseBoolean: function (s) { return String(s).toLowerCase() === 'true'; }, valueOf: function (v) { return !!v && String(v).toLowerCase() !== 'false'; } },
    Math: {
      abs: Math.abs, floor: Math.floor, ceil: Math.ceil, round: Math.round, max: Math.max, min: Math.min,
      pow: Math.pow, sqrt: Math.sqrt, random: Math.random, sin: Math.sin, cos: Math.cos, log: Math.log, PI: Math.PI
    },
    System: {
      currentTimeMillis: function () { return Date.now(); },
      nanoTime: function () { return Math.floor(Date.now() * 1000000); },
      getProperty: function () { return ''; },
      getenv: function () { return null; },
      lineSeparator: function () { return '\n'; }
    }
  };
  var Collections = {
    emptyList: function () { return new ArrayList(); },
    emptyMap: function () { return new HashMap(); },
    singletonList: function (v) { var list = new ArrayList(); list.add(v); return list; },
    singletonMap: function (k, v) { var map = new HashMap(); map.put(k, v); return map; },
    unmodifiableList: function (v) { return v; },
    unmodifiableMap: function (v) { return v; },
    reverse: function (item) {
      if (item && item.__a) item.__a.reverse();
      else if (Array.isArray(item)) item.reverse();
    },
    sort: function (item) {
      if (item && item.__a) item.__a.sort();
      else if (Array.isArray(item)) item.sort();
    }
  };
  var Arrays = {
    asList: function () {
      var list = new ArrayList();
      for (var i = 0; i < arguments.length; i++) {
        var arg = arguments[i];
        if (Array.isArray(arg)) for (var j = 0; j < arg.length; j++) list.add(arg[j]);
        else list.add(arg);
      }
      return list;
    },
    toString: function (arr) { return '[' + (Array.isArray(arr) ? arr : []).join(', ') + ']'; },
    copyOf: function (arr, len) {
      var out = (Array.isArray(arr) ? arr : []).slice(0, len == null ? (arr ? arr.length : 0) : Number(len));
      return out;
    },
    equals: function (a, b) { return JSON.stringify(a) === JSON.stringify(b); },
    sort: function (arr) { if (Array.isArray(arr)) arr.sort(); return arr; }
  };
  var Objects = {
    equals: function (a, b) { return a === b || (a != null && b != null && String(a) === String(b)); },
    hashCode: function (v) { var s = String(v); var h = 0; for (var i = 0; i < s.length; i++) h = ((h << 5) - h + s.charCodeAt(i)) | 0; return h; },
    toString: function (v) { return v == null ? 'null' : String(v); },
    isNull: function (v) { return v === null || v === undefined; },
    nonNull: function (v) { return v !== null && v !== undefined; },
    requireNonNull: function (v, msg) { if (v === null || v === undefined) throw new Error(msg == null ? 'null' : String(msg)); return v; }
  };
  JavaString.valueOf = function (v) { return String(v == null ? '' : v); };
  java.util = {
    HashMap: HashMap, LinkedHashMap: HashMap, TreeMap: HashMap, ArrayList: ArrayList, LinkedList: ArrayList, List: ArrayList,
    Arrays: Arrays, Collections: Collections, Objects: Objects, Random: JavaRandom, Date: JavaDate,
    UUID: { randomUUID: function () { return java.randomUUID(); }, fromString: function (s) { return String(s); } },
    Locale: { US: 'en_US', CHINA: 'zh_CN', ROOT: '', ENGLISH: 'en', getDefault: function () { return 'zh_CN'; } },
    concurrent: { TimeUnit: { SECONDS: { toMillis: function (v) { return Number(v) * 1000; } }, MILLISECONDS: { toMillis: function (v) { return Number(v); } } } }
  };
  java.io = {
    BufferedReader: BufferedReader, InputStreamReader: InputStreamReader,
    ByteArrayOutputStream: ByteArrayOutputStream, InputStream: JavaInputStream,
    ByteArrayInputStream: JavaByteArrayInputStream
  };
  java.net = {
    URL: JavaUrl,
    URI: JavaUrl,
    URLEncoder: {
      encode: function (s, charset) {
        var encoded = encodeURIComponent(String(s == null ? '' : s));
        encoded = encoded.replace(/%20/g, '+').replace(/[!'()*]/g, function (c) { return '%' + c.charCodeAt(0).toString(16).toUpperCase(); });
        return encoded;
      }
    },
    URLDecoder: {
      decode: function (s) {
        try { return decodeURIComponent(String(s == null ? '' : s).replace(/\+/g, ' ')); }
        catch (e) { return String(s == null ? '' : s); }
      }
    }
  };
  java.nio = {
    charset: {
      Charset: { forName: function (name) { return String(name == null ? 'UTF-8' : name); } },
      StandardCharsets: { UTF_8: 'UTF-8', ISO_8859_1: 'ISO-8859-1', US_ASCII: 'US-ASCII', UTF_16: 'UTF-16' }
    }
  };

  var Base64Class = {
    decode: function (data, flags) {
      var s = String(data == null ? '' : data);
      return parseJson(N.base64DecodeBytes(s), []);
    },
    encodeToString: function (data, flags) {
      var bytes = toUnsignedArray(data);
      try { return String(N.base64EncodeBytes(JSON.stringify(bytes))); }
      catch (e) { return N.base64Encode(bytesToString(bytes)); }
    },
    encode: function (data, flags) { return Base64Class.encodeToString(data, flags); }
  };
  java.util.Base64 = Base64Class;
  var javax = {
    crypto: {
      Mac: JavaMac,
      Cipher: JavaCipher,
      spec: { SecretKeySpec: SecretKeySpec, IvParameterSpec: IvParameterSpec }
    },
    xml: {
      bind: {
        DatatypeConverter: {
          parseBase64Binary: function (s) { return parseJson(N.base64DecodeBytes(String(s == null ? '' : s)), []); },
          printBase64Binary: function (b) { return String(N.base64EncodeBytes(JSON.stringify(toUnsignedArray(b)))); },
          parseHexBinary: function (s) { return hexToBytes(String(s == null ? '' : s)); },
          printHexBinary: function (b) { return bytesToHex(toByteArray(b)).toUpperCase(); }
        }
      }
    }
  };
  JavaMac.__className = 'Mac';
  JavaCipher.__className = 'Cipher';
  SecretKeySpec.__className = 'SecretKeySpec';
  IvParameterSpec.__className = 'IvParameterSpec';
  javax.xml.bind.DatatypeConverter.__className = 'DatatypeConverter';
  java.lang.String.__className = 'String';
  java.lang.StringBuilder.__className = 'StringBuilder';
  java.net.URLEncoder.__className = 'URLEncoder';
  Base64Class.__className = 'Base64';
  java.util.Base64 = Base64Class;
  java.util.Base64.NO_WRAP = 0;
  java.util.Base64.NO_PADDING = 1;
  java.util.Base64.CRLF = 2;
  java.util.Base64.DEFAULT = 0;

  function StrResponseClass(first, second, third, fourth) {
    if (first && typeof first === 'object' && first.__env) {
      return new StrResponse(first.__env);
    }
    if (first && typeof first === 'object' && (first.body !== undefined || first.code !== undefined)) {
      return new StrResponse(first);
    }
    return new StrResponse({
      body: second == null ? '' : String(second),
      url: first == null ? '' : String(first),
      code: third == null ? 200 : Number(third),
      headers: fourth || {}
    });
  }
  StrResponseClass.__className = 'StrResponse';
  var Packages = {
    java: java,
    javax: javax,
    io: {
      legado: {
        app: {
          help: {
            http: { StrResponse: StrResponseClass }
          }
        }
      }
    },
    org: {
      jsoup: {
        Jsoup: {
          parse: function (html) {
            var doc = new JsElement(String(html == null ? '' : html));
            doc.__isDocument = true;
            return doc;
          },
          parseBodyFragment: function (html) {
            var doc = new JsElement(String(html == null ? '' : html));
            doc.__isDocument = true;
            return doc;
          },
          connect: function (url) {
            var conn = new HttpConn(String(url));
            var wrapper = {
              header: function (k, v) { conn.header(k, v); return wrapper; },
              userAgent: function (u) { conn.header('User-Agent', u); return wrapper; },
              cookies: function () { return wrapper; },
              data: function (k, v) { if (typeof k === 'string' && arguments.length > 1) conn.header('X-Form', k + '=' + v); else conn.data(k); return wrapper; },
              method: function (m) { conn.method(m); return wrapper; },
              timeout: function () { return wrapper; },
              execute: function () { return conn.execute(); },
              get: function () { return new JsElement(conn.get().body()); },
              post: function () { return new JsElement(conn.post().body()); }
            };
            return wrapper;
          }
        }
      }
    }
  };
  Packages.java.net = java.net;
  Packages.java.lang = java.lang;
  Packages.java.util = java.util;
  Packages.java.io = java.io;
  Packages.android = { util: { Base64: Base64Class }, text: { TextUtils: { isEmpty: function (s) { return s == null || String(s).length === 0; }, join: function (delimiter, items) { return Array.isArray(items) ? items.join(String(delimiter)) : String(items == null ? '' : items); }, equals: function (a, b) { return String(a == null ? '' : a) === String(b == null ? '' : b); } } } };
  Packages.android.util.Base64 = Base64Class;
  Packages.java.nio = java.nio;
  Packages.java.security = {};
  function JsoupElement(tag) {
    var name = String(tag == null ? '' : tag).replace(/[^A-Za-z0-9:_-]/g, '');
    return new JsElement('<' + name + '></' + name + '>');
  }
  JsoupElement.prototype = JsElement.prototype;
  Packages.org.jsoup.nodes = { Element: JsoupElement, Document: JsElement, Elements: JsElements };
  Packages.org.jsoup.select = { Elements: JsElements };
  Packages.com = {
    jayway: {
      jsonpath: {
        JsonPath: {
          read: function (json, path) {
            var raw = N.jsonPath(String(json == null ? '' : json), String(path == null ? '' : path));
            return parseJson(raw, null);
          },
          parse: function (json) {
            return { read: function (path) { return Packages.com.jayway.jsonpath.JsonPath.read(json, path); } };
          }
        }
      }
    }
  };
  var okhttp3 = {};
  function OkHttpMediaType(type) {
    this.__type = String(type == null ? '' : type);
    var main = this.__type.split(';')[0].trim();
    var parts = main.split('/');
    this.__typeName = parts[0] || '';
    this.__subtype = parts[1] || '';
  }
  OkHttpMediaType.prototype.type = function () { return this.__typeName; };
  OkHttpMediaType.prototype.subtype = function () { return this.__subtype; };
  OkHttpMediaType.prototype.charset = function () {
    var m = /charset=([^;]+)/i.exec(this.__type);
    return m ? String(m[1]).replace(/^"|"$/g, '') : null;
  };
  OkHttpMediaType.prototype.toString = function () { return this.__type; };
  okhttp3.MediaType = {
    parse: function (type) { return new OkHttpMediaType(type); },
    get: function (type) { return new OkHttpMediaType(type); }
  };
  function OkHttpHeaders(map) {
    this.__map = {};
    if (map) this.__addAll(map);
  }
  OkHttpHeaders.prototype.__addAll = function (map) {
    if (!map) return;
    if (typeof map === 'string') map = parseJson(map, {});
    if (map && map.__map) map = map.__map;
    if (map && map.__m) map = map.__m;
    if (map && typeof map === 'object') {
      for (var k in map) {
        if (Object.prototype.hasOwnProperty.call(map, k) && k !== '__m' && k !== '__order' && typeof map[k] !== 'function') {
          this.__map[String(k).toLowerCase()] = { name: String(k), value: String(map[k]) };
        }
      }
    }
  };
  OkHttpHeaders.prototype.get = function (name) {
    var v = this.__map[String(name).toLowerCase()];
    return v ? v.value : null;
  };
  OkHttpHeaders.prototype.values = function (name) { var v = this.get(name); return v == null ? [] : [v]; };
  OkHttpHeaders.prototype.names = function () {
    var out = [];
    for (var k in this.__map) if (Object.prototype.hasOwnProperty.call(this.__map, k)) out.push(this.__map[k].name);
    return out;
  };
  OkHttpHeaders.prototype.toMultimap = function () { return new HashMap(); };
  OkHttpHeaders.prototype.toString = function () {
    var out = [];
    for (var k in this.__map) if (Object.prototype.hasOwnProperty.call(this.__map, k)) out.push(this.__map[k].name + ': ' + this.__map[k].value);
    return out.join('\n');
  };
  function OkHttpHeadersBuilder() { this.__headers = new OkHttpHeaders(); }
  OkHttpHeadersBuilder.prototype.add = function (name, value) { this.__headers.__map[String(name).toLowerCase()] = { name: String(name), value: String(value == null ? '' : value) }; return this; };
  OkHttpHeadersBuilder.prototype.set = OkHttpHeadersBuilder.prototype.add;
  OkHttpHeadersBuilder.prototype.removeAll = function (name) { delete this.__headers.__map[String(name).toLowerCase()]; return this; };
  OkHttpHeadersBuilder.prototype.build = function () { return this.__headers; };
  okhttp3.Headers = function (headers) { return new OkHttpHeaders(headers); };
  okhttp3.Headers.of = function () {
    var list = [];
    for (var i = 0; i < arguments.length; i++) list.push(arguments[i]);
    var map = {};
    for (var j = 0; j + 1 < list.length; j += 2) map[String(list[j])] = list[j + 1];
    return new OkHttpHeaders(map);
  };
  okhttp3.Headers.Builder = OkHttpHeadersBuilder;

  function OkHttpRequestBody(content, contentType, rawBytes) {
    this.__bytes = rawBytes || stringToBytes(String(content == null ? '' : content));
    this.__content = bytesToString(this.__bytes);
    this.__contentType = contentType || null;
  }
  OkHttpRequestBody.prototype.toString = function () { return this.__content; };
  OkHttpRequestBody.prototype.contentType = function () { return this.__contentType; };
  OkHttpRequestBody.prototype.contentLength = function () { return this.__bytes.length; };
  OkHttpRequestBody.prototype.toByteArray = function () { return this.__bytes.slice(); };

  okhttp3.RequestBody = {
    create: function (a, b, c, d) {
      var type = null;
      var content = '';
      var rawBytes = null;
      var toMedia = function (v) {
        if (v && v.__type !== undefined) return new OkHttpMediaType(v.__type);
        if (typeof v === 'string' && v.indexOf('/') > 0 && v.indexOf(' ') < 0) return new OkHttpMediaType(v);
        return null;
      };
      var mediaA = toMedia(a);
      var mediaB = toMedia(b);
      if (mediaA) {
        type = mediaA;
        if (Array.isArray(b) || (b && typeof b.length === 'number' && typeof b !== 'string')) {
          rawBytes = toUnsignedArray(b);
          content = bytesToString(rawBytes);
        } else {
          content = String(b == null ? '' : b);
        }
      } else if (mediaB && !(typeof a === 'string' && c !== undefined)) {
        type = mediaB;
        if (Array.isArray(a) || (a && typeof a.length === 'number' && typeof a !== 'string')) {
          rawBytes = toUnsignedArray(a);
          content = bytesToString(rawBytes);
        } else {
          content = String(a == null ? '' : a);
        }
      } else if (typeof a === 'string' && c !== undefined) {
        type = toMedia(a);
        content = String(b == null ? '' : b);
      } else {
        if (Array.isArray(a) || (a && typeof a.length === 'number' && typeof a !== 'string')) {
          rawBytes = toUnsignedArray(a);
          content = bytesToString(rawBytes);
        } else {
          content = String(a == null ? '' : a);
        }
      }
      return new OkHttpRequestBody(content, type, rawBytes);
    }
  };
  function okHttpBodyText(body) {
    if (body == null) return '';
    if (body instanceof OkHttpRequestBody) return body.__content;
    if (Array.isArray(body) || (body && typeof body.length === 'number' && typeof body !== 'string')) return bytesToString(toUnsignedArray(body));
    if (body && typeof body.toString === 'function') {
      try { var s = body.toString(); if (typeof s === 'string') return s; } catch (e) {}
    }
    return String(body);
  }
  function okHttpBodyType(body) {
    return (body instanceof OkHttpRequestBody && body.__contentType) ? body.__contentType : null;
  }
  function copyHeadersFrom(arg) {
    var out = {};
    if (!arg) return out;
    if (arg instanceof OkHttpHeaders || (arg && arg.__map)) {
      for (var k in arg.__map) if (Object.prototype.hasOwnProperty.call(arg.__map, k)) out[arg.__map[k].name] = arg.__map[k].value;
      return out;
    }
    var normalized = normalizeHeaders(arg);
    for (var name in normalized) if (Object.prototype.hasOwnProperty.call(normalized, name)) out[name] = normalized[name];
    return out;
  }
  function OkHttpRequest() {
    this.__url = '';
    this.__method = 'GET';
    this.__headers = {};
    this.__body = null;
    this.__tag = null;
  }
  OkHttpRequest.prototype.url = function () { return this.__url; };
  OkHttpRequest.prototype.method = function () { return this.__method; };
  OkHttpRequest.prototype.headers = function () { return new OkHttpHeaders(this.__headers); };
  OkHttpRequest.prototype.header = function (name) {
    for (var k in this.__headers) if (String(k).toLowerCase() === String(name).toLowerCase()) return String(this.__headers[k]);
    return null;
  };
  OkHttpRequest.prototype.body = function () { return this.__body; };
  OkHttpRequest.prototype.tag = function () { return this.__tag; };
  OkHttpRequest.prototype.newBuilder = function () {
    var b = new OkHttpRequestBuilder();
    b.__req.__url = this.__url;
    b.__req.__method = this.__method;
    b.__req.__headers = copyHeadersFrom(this.__headers);
    b.__req.__body = this.__body;
    b.__req.__tag = this.__tag;
    return b;
  };
  function OkHttpResponseBody(env) {
    this.__env = env || {};
  }
  OkHttpResponseBody.prototype.string = function () {
    var body = this.__env.body;
    if (typeof body === 'string') return body;
    if (body == null) return '';
    return bytesToString(toUnsignedArray(body));
  };
  OkHttpResponseBody.prototype.bytes = function () {
    var body = this.__env.body;
    if (Array.isArray(body) || (body && typeof body.length === 'number' && typeof body !== 'string')) return toUnsignedArray(body);
    return stringToBytes(String(body == null ? '' : body));
  };
  OkHttpResponseBody.prototype.byteStream = function () { return new JavaByteArrayInputStream(this.bytes()); };
  OkHttpResponseBody.prototype.contentType = function () {
    var ct = null;
    for (var k in (this.__env.headers || {})) if (String(k).toLowerCase() === 'content-type') ct = this.__env.headers[k];
    return ct ? new OkHttpMediaType(ct) : null;
  };
  OkHttpResponseBody.prototype.contentLength = function () { return this.bytes().length; };
  OkHttpResponseBody.prototype.close = function () {};
  function OkHttpResponse(env) {
    this.__env = env || { body: '', url: '', code: 200, headers: {} };
  }
  OkHttpResponse.prototype.code = function () { return Number(this.__env.code || 200); };
  OkHttpResponse.prototype.message = function () { return String(this.__env.message || (this.code() < 400 ? 'OK' : 'Error')); };
  OkHttpResponse.prototype.isSuccessful = function () { var c = this.code(); return c >= 200 && c < 300; };
  OkHttpResponse.prototype.url = function () { return String(this.__env.url || ''); };
  OkHttpResponse.prototype.header = function (name) { return this.headers().get(name); };
  OkHttpResponse.prototype.headers = function () { return new OkHttpHeaders(this.__env.headers || {}); };
  OkHttpResponse.prototype.close = function () {};
  OkHttpResponse.prototype.body = function () { return new OkHttpResponseBody(this.__env); };
  OkHttpResponse.prototype.peekBody = function () { return new OkHttpResponseBody(this.__env); };
  OkHttpResponse.prototype.request = function () { return this.__request || new OkHttpRequest(); };
  OkHttpResponse.prototype.protocol = function () { return okhttp3.Protocol.HTTP_1_1; };
  okhttp3.Protocol = { HTTP_1_1: { toString: function () { return 'http/1.1'; } }, HTTP_2: { toString: function () { return 'h2'; } } };

  function timeUnitToMillis(value, unit) {
    if (unit && typeof unit.toMillis === 'function') return Number(unit.toMillis(Number(value) || 0));
    if (unit && typeof unit === 'object') {
      for (var k in unit) if (typeof unit[k] === 'function') return Number(unit[k](Number(value) || 0));
    }
    return Number(value) || 0;
  }
  function withUrlTimeout(url, timeoutMs) {
    if (!timeoutMs || timeoutMs <= 0) return url;
    var value = String(url || '');
    var idx = value.lastIndexOf(',');
    if (idx >= 0) {
      var opts = parseJson(value.slice(idx + 1).trim(), null);
      if (opts && typeof opts === 'object' && !Array.isArray(opts)) {
        opts.timeout = Math.round(timeoutMs);
        return value.slice(0, idx) + ',' + JSON.stringify(opts);
      }
    }
    return value + ',{"timeout":' + Math.round(timeoutMs) + '}';
  }
  function OkHttpCall(req, timeoutMs) {
    this.__req = req;
    this.__timeoutMs = Number(timeoutMs) || 0;
  }
  OkHttpCall.prototype.execute = function () {
    var req = this.__req;
    var body = okHttpBodyText(req.__body);
    var headers = copyHeadersFrom(req.__headers);
    var mediaType = okHttpBodyType(req.__body);
    if (mediaType && !Object.keys(headers).some(function (k) { return k.toLowerCase() === 'content-type'; })) {
      headers['Content-Type'] = String(mediaType);
    }
    var url = withUrlTimeout(req.__url, this.__timeoutMs);
    var env = request(req.__method, url, body, headers);
    var response = new OkHttpResponse(env);
    response.__request = req;
    return response;
  };
  OkHttpCall.prototype.enqueue = function (callback) {
    var self = this;
    try {
      var response = self.execute();
      if (callback) {
        if (typeof callback === 'function') callback(response);
        else if (typeof callback.onResponse === 'function') callback.onResponse(self, response);
      }
    } catch (e) {
      if (callback) {
        if (typeof callback.onFailure === 'function') callback.onFailure(self, e);
        else if (typeof callback === 'function') callback(null, e);
      } else {
        throw e;
      }
    }
  };
  OkHttpCall.prototype.cancel = function () {};
  OkHttpCall.prototype.isExecuted = function () { return false; };
  function OkHttpClient(timeoutMs) { this.__timeoutMs = Number(timeoutMs) || 0; }
  OkHttpClient.prototype.newCall = function (requestObj) { return new OkHttpCall(requestObj, this.__timeoutMs); };
  OkHttpClient.prototype.newBuilder = function () {
    var b = new OkHttpClientBuilder();
    b.__connectTimeout = this.__timeoutMs;
    return b;
  };
  function OkHttpClientBuilder() {
    this.__connectTimeout = 0;
    this.__readTimeout = 0;
    this.__writeTimeout = 0;
    this.__callTimeout = 0;
  }
  OkHttpClientBuilder.prototype.connectTimeout = function (value, unit) { this.__connectTimeout = timeUnitToMillis(value, unit); return this; };
  OkHttpClientBuilder.prototype.readTimeout = function (value, unit) { this.__readTimeout = timeUnitToMillis(value, unit); return this; };
  OkHttpClientBuilder.prototype.writeTimeout = function (value, unit) { this.__writeTimeout = timeUnitToMillis(value, unit); return this; };
  OkHttpClientBuilder.prototype.callTimeout = function (value, unit) { this.__callTimeout = timeUnitToMillis(value, unit); return this; };
  OkHttpClientBuilder.prototype.retryOnConnectionFailure = function () { return this; };
  OkHttpClientBuilder.prototype.followRedirects = function () { return this; };
  OkHttpClientBuilder.prototype.followSslRedirects = function () { return this; };
  OkHttpClientBuilder.prototype.addInterceptor = function () { return this; };
  OkHttpClientBuilder.prototype.addNetworkInterceptor = function () { return this; };
  OkHttpClientBuilder.prototype.cookieJar = function () { return this; };
  OkHttpClientBuilder.prototype.cache = function () { return this; };
  OkHttpClientBuilder.prototype.proxy = function () { return this; };
  OkHttpClientBuilder.prototype.sslSocketFactory = function () { return this; };
  OkHttpClientBuilder.prototype.hostnameVerifier = function () { return this; };
  OkHttpClientBuilder.prototype.authenticator = function () { return this; };
  OkHttpClientBuilder.prototype.connectionPool = function () { return this; };
  OkHttpClientBuilder.prototype.eventListener = function () { return this; };
  OkHttpClientBuilder.prototype.build = function () {
    var timeout = this.__callTimeout || this.__readTimeout || this.__connectTimeout || this.__writeTimeout || 0;
    return new OkHttpClient(timeout);
  };
  OkHttpClient.Builder = OkHttpClientBuilder;
  function OkHttpRequestBuilder() { this.__req = new OkHttpRequest(); }
  OkHttpRequestBuilder.prototype.url = function (url) { this.__req.__url = String(url == null ? '' : url); return this; };
  OkHttpRequestBuilder.prototype.addHeader = function (name, value) { this.__req.__headers[String(name)] = String(value == null ? '' : value); return this; };
  OkHttpRequestBuilder.prototype.header = OkHttpRequestBuilder.prototype.addHeader;
  OkHttpRequestBuilder.prototype.headers = function (headers) {
    var copied = copyHeadersFrom(headers);
    this.__req.__headers = copied;
    return this;
  };
  OkHttpRequestBuilder.prototype.removeHeader = function (name) {
    for (var k in this.__req.__headers) if (String(k).toLowerCase() === String(name).toLowerCase()) delete this.__req.__headers[k];
    return this;
  };
  OkHttpRequestBuilder.prototype.tag = function (tag) { this.__req.__tag = tag; return this; };
  OkHttpRequestBuilder.prototype.get = function () { this.__req.__method = 'GET'; this.__req.__body = null; return this; };
  OkHttpRequestBuilder.prototype.head = function () { this.__req.__method = 'HEAD'; this.__req.__body = null; return this; };
  OkHttpRequestBuilder.prototype.post = function (body) { this.__req.__method = 'POST'; this.__req.__body = body; return this; };
  OkHttpRequestBuilder.prototype.put = function (body) { this.__req.__method = 'PUT'; this.__req.__body = body; return this; };
  OkHttpRequestBuilder.prototype.delete = function (body) { this.__req.__method = 'DELETE'; this.__req.__body = body == null ? null : body; return this; };
  OkHttpRequestBuilder.prototype.patch = function (body) { this.__req.__method = 'PATCH'; this.__req.__body = body; return this; };
  OkHttpRequestBuilder.prototype.method = function (method, body) { this.__req.__method = String(method == null ? 'GET' : method).toUpperCase(); this.__req.__body = body == null ? null : body; return this; };
  OkHttpRequestBuilder.prototype.build = function () { return this.__req; };
  OkHttpRequest.Builder = OkHttpRequestBuilder;
  okhttp3.OkHttpClient = OkHttpClient;
  okhttp3.Request = { Builder: OkHttpRequestBuilder };
  okhttp3.Response = OkHttpResponse;
  okhttp3.ResponseBody = {
    create: function (type, content) { return new OkHttpResponseBody({ body: content }); }
  };
  okhttp3.HttpUrl = {
    parse: function (url) { return new JavaUrl(String(url == null ? '' : url)); },
    get: function (url) { return new JavaUrl(String(url == null ? '' : url)); }
  };
  okhttp3.ConnectionPool = function () { return {}; };
  Packages.okhttp3 = okhttp3;
  Packages.javax = javax;

  var org = Packages.org;
  var source = {
    getVariable: function () { return String(N.sourceVarGet() || ''); },
    setVariable: function (v) { N.sourceVarSet(String(v == null ? '' : v)); return true; },
    put: function (k, v) { return String(N.sourcePut(String(k), String(v == null ? '' : v))); },
    get: function (k) { return String(N.sourceGet(String(k)) || ''); },
    getKey: function () { return String((globalThis.__sourceInfo || {}).key || ''); },
    refreshExplore: function () {},
    refreshJSLib: function () {},
    getLoginInfoMap: function () {
      var raw = N.cacheGet('userInfo_' + source.getKey());
      var map = new HashMap();
      if (raw === undefined || raw === null) return map;
      var parsed = parseJson(String(raw), null);
      if (parsed && typeof parsed === 'object') {
        for (var key in parsed) {
          if (Object.prototype.hasOwnProperty.call(parsed, key)) map.put(key, String(parsed[key]));
        }
      }
      return map;
    },
    getLoginInfo: function () {
      var raw = N.cacheGet('userInfo_' + source.getKey());
      return (raw === undefined || raw === null) ? null : String(raw);
    },
    putLoginInfo: function (info) {
      var text = String(info == null ? '' : info);
      return !!N.cacheSet('userInfo_' + source.getKey(), text);
    },
    removeLoginInfo: function () {
      return !!N.cacheDelete('userInfo_' + source.getKey());
    },
    putLoginHeader: function (header) {
      var text = String(header == null ? '' : header);
      var map = parseJson(text, null);
      if (map && typeof map === 'object') {
        var cookie = map.Cookie || map.cookie;
        if (cookie) N.cookieSet(source.getKey(), String(cookie));
      }
      N.cacheSet('loginHeader_' + source.getKey(), text);
    },
    removeLoginHeader: function () {
      N.cacheDelete('loginHeader_' + source.getKey());
      N.cookieSet(source.getKey(), '');
    },
    getLoginHeader: function () {
      var raw = N.cacheGet('loginHeader_' + source.getKey());
      return (raw === undefined || raw === null) ? null : String(raw);
    },
    getLoginHeaderMap: function () {
      var raw = this.getLoginHeader();
      if (raw === null) return null;
      var parsed = parseJson(String(raw), null);
      if (!parsed || typeof parsed !== 'object') return null;
      var map = new HashMap();
      for (var key in parsed) {
        if (Object.prototype.hasOwnProperty.call(parsed, key)) map.put(key, String(parsed[key]));
      }
      return map;
    },
    getHeader: function () { return ''; }
  };
  for (var sourceKey in (globalThis.__sourceInfo || {})) {
    if (Object.prototype.hasOwnProperty.call(globalThis.__sourceInfo, sourceKey)) {
      source[sourceKey] = globalThis.__sourceInfo[sourceKey];
    }
  }

  function makeBook() {
    var book = globalThis.__bookInfo || {};
    var vars = {};
    book.getVariable = function (k) { return String(N.bookVarGet(String(k)) || ''); };
    book.putVariable = function (k, v) { N.bookVarSet(String(k), String(v == null ? '' : v)); return v; };
    book.get = function (k) {
      if (book[k] !== undefined) return book[k];
      return book.getVariable(k);
    };
    return book;
  }
  function makeChapter() {
    var chapter = globalThis.__chapterInfo || {};
    chapter.getVariable = function (k) { return String(N.chapterVarGet(String(k)) || ''); };
    chapter.putVariable = function (k, v) { N.chapterVarSet(String(k), String(v == null ? '' : v)); return v; };
    return chapter;
  }
  function makeRssArticle() {
    var article = globalThis.__rssArticleInfo || {};
    var vars = {};
    if (typeof article.variable === 'string' && article.variable) {
      vars = parseJson(article.variable, {}) || {};
    }
    article.getVariable = function (k) { return String(vars[String(k)] == null ? '' : vars[String(k)]); };
    article.putVariable = function (k, v) { vars[String(k)] = String(v == null ? '' : v); article.variable = JSON.stringify(vars); return v; };
    article.get = function (k) { return article[k] !== undefined ? article[k] : article.getVariable(k); };
    return article;
  }

  function cookieTarget(url) {
    if (url === undefined || url === null || url === '') {
      try { return String(source.getKey() || ''); } catch (e) { return ''; }
    }
    return String(url);
  }
  var cookie = {
    getCookie: function (url) { return String(N.cookieGet(cookieTarget(url)) || ''); },
    getKey: function (url, key) {
      var result = java.getCookie(cookieTarget(url), key);
      return result;
    },
    setCookie: function (url, value) { return N.cookieSet(cookieTarget(url), String(value)); },
    replaceCookie: function (url, value) { return N.cookieSet(cookieTarget(url), String(value)); },
    removeCookie: function () { return true; },
    setWebCookie: function (url, value) { return N.cookieSet(cookieTarget(url), String(value)); }
  };
  var memoryCache = {};
  var cache = {
    put: function (key, value) { N.cacheSet(String(key), String(value == null ? '' : value)); return value; },
    get: function (key) {
      var value = N.cacheGet(String(key));
      return (value === undefined || value === null) ? null : String(value);
    },
    delete: function (key) { return N.cacheDelete(String(key)); },
    putFile: function (key, value) { N.cacheSet(String(key), String(value == null ? '' : value)); return value; },
    getFile: function (key) { return cache.get(key); },
    putMemory: function (key, value) { memoryCache[String(key)] = value; return value; },
    getFromMemory: function (key) { var v = memoryCache[String(key)]; return v === undefined ? null : v; },
    deleteMemory: function (key) { delete memoryCache[String(key)]; return true; }
  };

  var infoMap = {};
  (function () {
    var raw = N.cacheGet('__info_map');
    var data = parseJson(raw, {}) || {};
    function own(k) { return typeof infoMap[k] !== 'function' && String(k).indexOf('__') !== 0; }
    function collect() {
      var out = {};
      for (var k in infoMap) {
        if (Object.prototype.hasOwnProperty.call(infoMap, k) && own(k)) out[k] = String(infoMap[k]);
      }
      return out;
    }
    function replace(value) {
      for (var oldKey in infoMap) {
        if (Object.prototype.hasOwnProperty.call(infoMap, oldKey) && own(oldKey)) delete infoMap[oldKey];
      }
      if (value && typeof value === 'object') {
        for (var k in value) {
          if (Object.prototype.hasOwnProperty.call(value, k)) infoMap[String(k)] = String(value[k] == null ? '' : value[k]);
        }
      }
    }
    for (var k in data) {
      if (Object.prototype.hasOwnProperty.call(data, k)) infoMap[String(k)] = String(data[k] == null ? '' : data[k]);
    }
    infoMap.get = function (key) {
      if (arguments.length === 0) return collect();
      return own(String(key)) && Object.prototype.hasOwnProperty.call(infoMap, String(key)) ? String(infoMap[String(key)]) : null;
    };
    infoMap.set = function (value) { replace(value); return null; };
    infoMap.put = function (k, v) { infoMap[String(k)] = String(v == null ? '' : v); return v; };
    infoMap.remove = function (k) {
      var key = String(k);
      var old = own(key) && Object.prototype.hasOwnProperty.call(infoMap, key) ? infoMap[key] : null;
      delete infoMap[key];
      return old;
    };
    infoMap.containsKey = function (k) { return own(String(k)) && Object.prototype.hasOwnProperty.call(infoMap, String(k)); };
    infoMap.containsValue = function (v) {
      var m = collect();
      for (var k in m) if (m[k] === String(v)) return true;
      return false;
    };
    infoMap.size = function () { var m = collect(), n = 0; for (var k in m) n++; return n; };
    infoMap.isEmpty = function () { return infoMap.size() === 0; };
    infoMap.clear = function () { replace({}); };
    infoMap.save = function () { N.cacheSet('__info_map', JSON.stringify(collect())); return true; };
    infoMap.saveNow = infoMap.save;
  })();

  try {
    Object.defineProperty(java, 'url', {
      get: function () { return String(globalThis.url || ''); },
      enumerable: true, configurable: true
    });
    Object.defineProperty(java, 'urlNoQuery', {
      get: function () {
        var u = String(globalThis.url || '');
        var i = u.indexOf('?');
        return i < 0 ? u : u.substring(0, i);
      },
      enumerable: true, configurable: true
    });
  } catch (e) {}
  globalThis.java = java;
  globalThis.JavaImporter = JavaImporter;
  globalThis.Packages = Packages;
  globalThis.infoMap = infoMap;
  globalThis.org = org;
  globalThis.source = source;
  globalThis.book = makeBook();
  globalThis.chapter = makeChapter();
  globalThis.rssArticle = makeRssArticle();
  globalThis.cookie = cookie;
  globalThis.cache = cache;
  globalThis.Jsoup = org.jsoup.Jsoup;
  globalThis.__engineResetJavaMemory = function () {
    memoryCache = {};
    currentContent = null;
    currentContentBase = null;
  };
})();
