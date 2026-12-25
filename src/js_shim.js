(function () {
  var N = globalThis.__native || {};

  var cryptoJsValue = null;
  var cryptoJsLoading = false;
  function loadCryptoJs() {
    if (cryptoJsValue) return cryptoJsValue;
    if (cryptoJsLoading) return null;
    cryptoJsLoading = true;
    try {
      (0, eval)(String(N.cryptoJsSource()));
      var value = cryptoJsValue;
      if (!value) {
        try { value = globalThis.CryptoJS; } catch (e) { value = null; }
      }
      if (value && value.lib && value.lib.WordArray) {
        value.lib.WordArray.random = function (nBytes) {
          var words = [];
          for (var i = 0; i < nBytes; i += 4) words.push(N.cryptoRandomInt());
          return value.lib.WordArray.create(words, nBytes);
        };
      }
      cryptoJsValue = value;
      return cryptoJsValue;
    } finally {
      cryptoJsLoading = false;
    }
  }
  try {
    Object.defineProperty(globalThis, 'CryptoJS', {
      configurable: true, enumerable: true,
      get: loadCryptoJs,
      set: function (value) { cryptoJsValue = value; }
    });
  } catch (e) {}

  function parseJson(raw, fallback) {
    try { return JSON.parse(String(raw)); } catch (e) { return fallback; }
  }
  function toUnsignedArray(value) {
    var out = [];
    if (!value) return out;
    if (typeof value === 'string') return stringToBytes(value);
    for (var i = 0; i < value.length; i++) out.push(Number(value[i]) & 255);
    return out;
  }
  function stringToBytes(s) {
    var out = [], str = String(s == null ? '' : s);
    for (var i = 0; i < str.length; i++) {
      var c = str.charCodeAt(i);
      if (c < 0x80) out.push(c);
      else if (c < 0x800) {
        out.push(0xc0 | (c >> 6)); out.push(0x80 | (c & 63));
      } else if (c >= 0xd800 && c <= 0xdbff && i + 1 < str.length) {
        var c2 = str.charCodeAt(++i);
        var cp = 0x10000 + ((c - 0xd800) << 10) + (c2 - 0xdc00);
        out.push(0xf0 | (cp >> 18)); out.push(0x80 | ((cp >> 12) & 63));
        out.push(0x80 | ((cp >> 6) & 63)); out.push(0x80 | (cp & 63));
      } else {
        out.push(0xe0 | (c >> 12)); out.push(0x80 | ((c >> 6) & 63));
        out.push(0x80 | (c & 63));
      }
    }
    return out;
  }
  function bytesToString(bytes) {
    var out = '', i = 0;
    while (i < bytes.length) {
      var b = Number(bytes[i++]) & 255;
      if (b < 0x80) out += String.fromCharCode(b);
      else if (b >= 0xc0 && b < 0xe0 && i < bytes.length) {
        out += String.fromCharCode(((b & 31) << 6) | (Number(bytes[i++]) & 63));
      } else if (b >= 0xe0 && b < 0xf0 && i + 1 < bytes.length) {
        out += String.fromCharCode(((b & 15) << 12) | ((Number(bytes[i]) & 63) << 6) | (Number(bytes[i + 1]) & 63));
        i += 2;
      } else if (b >= 0xf0 && i + 2 < bytes.length) {
        var cp = ((b & 7) << 18) | ((Number(bytes[i]) & 63) << 12) | ((Number(bytes[i + 1]) & 63) << 6) | (Number(bytes[i + 2]) & 63);
        i += 3;
        cp -= 0x10000;
        out += String.fromCharCode(0xd800 + (cp >> 10), 0xdc00 + (cp & 1023));
      } else out += String.fromCharCode(b);
    }
    return out;
  }

  function bytesToHex(bytes) {
    var out = '';
    for (var i = 0; i < bytes.length; i++) {
      var b = Number(bytes[i]) & 255;
      out += (b < 16 ? '0' : '') + b.toString(16);
    }
    return out;
  }
  function hexToBytes(hex) {
    var str = String(hex == null ? '' : hex).replace(/[^0-9a-fA-F]/g, ''), out = [];
    for (var i = 0; i + 1 < str.length; i += 2) out.push(parseInt(str.substring(i, i + 2), 16));
    return out;
  }

  function isByteSequence(value) {
    return Array.isArray(value) || (value && typeof value === 'object' && typeof value.length === 'number' && typeof value !== 'string');
  }
  function toByteArray(value) {
    if (typeof value === 'string') return stringToBytes(value);
    var out = [];
    if (value && typeof value.length === 'number') {
      for (var i = 0; i < value.length; i++) out.push(Number(value[i]) & 255);
    }
    return out;
  }
  function SymmetricCrypto(transformation, key, iv) {
    this.__transformation = String(transformation == null ? '' : transformation);
    this.__key = key;
    this.__iv = iv;
  }
  SymmetricCrypto.prototype.__run = function (op, data, format) {
    var keyIsBytes = isByteSequence(this.__key);
    var ivIsBytes = isByteSequence(this.__iv);
    var dataIsBytes = isByteSequence(data);
    var keyValue = keyIsBytes ? toByteArray(this.__key) : String(this.__key == null ? '' : this.__key);
    var ivValue = ivIsBytes ? toByteArray(this.__iv) : String(this.__iv == null ? '' : this.__iv);
    var dataValue = dataIsBytes ? toByteArray(data) : String(data == null ? '' : data);
    var payload = JSON.stringify({
      op: op,
      transformation: this.__transformation,
      key: keyValue,
      iv: ivValue,
      data: dataValue,
      key_is_bytes: keyIsBytes,
      iv_is_bytes: ivIsBytes,
      data_is_bytes: dataIsBytes,
      format: format
    });
    var env = parseJson(N.symmetric(payload), { ok: false, error: 'symmetric crypto failed' });
    if (!env.ok) throw new Error(env.error || 'symmetric crypto failed');
    return String(env.value == null ? '' : env.value);
  };
  SymmetricCrypto.prototype.__runBytes = function (op, data) {
    var keyIsBytes = isByteSequence(this.__key);
    var ivIsBytes = isByteSequence(this.__iv);
    var dataIsBytes = isByteSequence(data);
    var keyValue = keyIsBytes ? toByteArray(this.__key) : String(this.__key == null ? '' : this.__key);
    var ivValue = ivIsBytes ? toByteArray(this.__iv) : String(this.__iv == null ? '' : this.__iv);
    var dataValue = dataIsBytes ? toByteArray(data) : String(data == null ? '' : data);
    var payload = JSON.stringify({
      op: op,
      transformation: this.__transformation,
      key: keyValue,
      iv: ivValue,
      data: dataValue,
      key_is_bytes: keyIsBytes,
      iv_is_bytes: ivIsBytes,
      data_is_bytes: dataIsBytes,
      format: 'raw-bytes'
    });
    var env = parseJson(N.symmetric(payload), { ok: false, error: 'symmetric crypto failed' });
    if (!env.ok) throw new Error(env.error || 'symmetric crypto failed');
    return parseJson(env.value, []);
  };
  SymmetricCrypto.prototype.encrypt = function (data) { return this.__runBytes('enc', data); };
  SymmetricCrypto.prototype.encryptBase64 = function (data) { return this.__run('enc', data, 'base64'); };
  SymmetricCrypto.prototype.encryptHex = function (data) { return this.__run('enc', data, 'hex'); };
  SymmetricCrypto.prototype.decrypt = function (data) { return this.__runBytes('dec', data); };
  SymmetricCrypto.prototype.decryptStr = function (data) { return this.__run('dec', data, 'auto'); };
  SymmetricCrypto.prototype.setIv = function (iv) { this.__iv = iv; return this; };

  function JsElement(html, context, docId) {
    this.__htmlRaw = (html === null || html === undefined) ? null : String(html);
    this.__htmlVersion = this.__htmlRaw === null ? undefined : 0;
    this.__docId = (docId === undefined || docId === null) ? null : Number(docId);
    if (this.__docId === null && this.__htmlRaw !== null && typeof N.registerDoc === 'function') {
      try {
        var registered = Number(N.registerDoc(this.__htmlRaw));
        if (registered > 0) this.__docId = registered;
      } catch (e) {}
    }
    this.__ctx = context || null;
    this.__ctxFull = false;
    this.__ctxVersion = undefined;
    this.__isDocument = false;
    this.__owner = this;
    this.__path = [];
    this.__version = 0;
  }
  Object.defineProperty(JsElement.prototype, '__html', {
    configurable: true,
    get: function () {
      var owner = this.__owner || this;
      var version = owner.__version || 0;
      if (this.__htmlRaw === null || this.__htmlVersion !== version) {
        if (this.__hasDoc()) {
          var value = this.__docOp(this.__isDocument ? 'documentHtml' : 'outerHtml');
          this.__htmlRaw = value == null ? '' : String(value);
          this.__htmlVersion = version;
        } else if (this.__htmlRaw === null) {
          this.__htmlRaw = '';
        }
      }
      return this.__htmlRaw;
    },
    set: function (value) {
      this.__htmlRaw = String(value == null ? '' : value);
      this.__htmlVersion = (this.__owner && this.__owner.__version) || 0;
    }
  });
  JsElement.prototype.__isElement = true;
  JsElement.prototype.__hasDoc = function () {
    var owner = this.__owner || this;
    return owner && owner.__docId != null && typeof N.docOp === 'function';
  };
  JsElement.prototype.__docOp = function (op, a, b) {
    var owner = this.__owner || this;
    if (!this.__hasDoc()) return null;
    return N.docOp(
      Number(owner.__docId),
      !!owner.__isDocument,
      JSON.stringify(this.__path || []),
      String(op),
      a == null ? '' : String(a),
      b == null ? '' : String(b)
    );
  };
  JsElement.prototype.__docSelectBy = function (op, key, value) {
    var owner = this.__owner || this;
    if (!this.__hasDoc() || typeof N.docSelectBy !== 'function') return null;
    return N.docSelectBy(
      Number(owner.__docId),
      !!owner.__isDocument,
      JSON.stringify(this.__path || []),
      String(op),
      String(key == null ? '' : key),
      String(value == null ? '' : value)
    );
  };
  JsElement.prototype.__atPath = function (path) {
    var owner = this.__owner || this;
    var el = new JsElement(null, null, owner.__docId);
    el.__owner = owner;
    el.__path = path;
    return el;
  };
  function contextsToElements(contexts, owner, prefix) {
    var out = [];
    var ownerDoc = owner && owner.__docId != null ? owner.__docId : undefined;
    for (var i = 0; i < contexts.length; i++) {
      var item = contexts[i];
      var el = new JsElement(null, item, ownerDoc);
      el.__owner = owner;
      el.__path = (prefix || []).concat(item.path || []);
      out.push(el);
    }
    return new JsElements(out);
  }
  JsElement.prototype.__loadContext = function () {
    var ctx = this.__ctx;
    if (!ctx) return null;
    var owner = this.__owner || this;
    var version = owner.__version || 0;
    if (this.__ctxFull && this.__ctxVersion === version) return ctx;
    var raw = this.__docOp('context');
    if (raw != null) {
      var parsed = parseJson(raw, null);
      if (parsed) {
        this.__ctx = parsed;
        if (parsed.html != null) this.__html = String(parsed.html);
        this.__ctxFull = true;
        this.__ctxVersion = version;
        return parsed;
      }
    }
    this.__ctxFull = true;
    this.__ctxVersion = version;
    return ctx;
  };
  JsElement.prototype.select = function (selector) {
    var raw = this.__docOp('select', String(selector), this.__isDocument ? 'document' : 'wrapper');
    var contexts = parseJson(raw, []);
    var owner = this.__isDocument ? this : (this.__owner || this);
    var prefix = this.__isDocument ? [] : (this.__path || []);
    return contextsToElements(contexts, owner, prefix);
  };
  JsElement.prototype.__getBy = function (op, key, value) {
    var raw = this.__docSelectBy(op, key, value);
    var contexts = parseJson(raw, []);
    return contextsToElements(contexts, this.__owner || this, this.__path || []);
  };
  JsElement.prototype.selectFirst = function (selector) {
    return this.select(selector).first();
  };
  JsElement.prototype.__mutate = function (op, name, value) {
    var owner = this.__owner || this;
    var pathJson = JSON.stringify(this.__path || []);
    var packed = parseJson(
      N.mutateAt(
        Number(owner.__docId),
        !!owner.__isDocument,
        pathJson,
        String(op),
        name == null ? '' : String(name),
        value == null ? '' : String(value)
      ),
      null
    );
    if (!packed || !packed.found) return false;
    if (packed.root != null) owner.__html = String(packed.root);
    if (packed.target != null) {
      this.__html = String(packed.target);
    } else if (owner === this) {
      this.__html = owner.__html;
    } else if (op === 'remove') {
      this.__html = '';
    } else {
      if (op === 'before' && this.__path && this.__path.length > 0) {
        this.__path[this.__path.length - 1] += 1;
      }
      var updated = this.__docOp('outerHtml');
      if (updated != null) this.__html = String(updated);
    }
    owner.__version = (owner.__version || 0) + 1;
    this.__ctxFull = false;
    return true;
  };
  JsElement.prototype.text = function (text) {
    if (arguments.length > 0) {
      this.__mutate('text', '', text);
      return this;
    }
    var result = this.__docOp('text');
    return result == null ? '' : result;
  };
  JsElement.prototype.ownText = function () {
    var result = this.__docOp('ownText');
    return result == null ? '' : result;
  };
  JsElement.prototype.html = function (html) {
    if (arguments.length > 0) {
      this.__mutate('html', '', html);
      return this;
    }
    var result = this.__docOp(this.__isDocument ? 'documentHtml' : 'innerHtml');
    return result == null ? '' : result;
  };
  JsElement.prototype.outerHtml = function () {
    if (this.__isDocument) {
      var docResult = this.__docOp('documentHtml');
      return docResult == null ? '' : docResult;
    }
    if ((this.__path || []).length === 0) return this.__html;
    var result = this.__docOp('outerHtml');
    return result == null ? '' : result;
  };
  JsElement.prototype.body = function () {
    var body = this.select('body').first();
    if (body) return body;
    return new JsElement(N.body(this.__html));
  };
  JsElement.prototype.head = function () {
    var head = this.select('head').first();
    if (head) return head;
    return new JsElement(N.head(this.__html));
  };
  JsElement.prototype.data = function () {
    var result = this.__docOp('data');
    return result == null ? '' : result;
  };
  JsElement.prototype.attr = function (name, value) {
    if (arguments.length > 1) {
      this.__mutate('attr', String(name), value);
      return this;
    }
    var result = this.__docOp('attr', String(name));
    return result == null ? '' : String(result);
  };
  JsElement.prototype.removeAttr = function (name) {
    this.__mutate('removeAttr', String(name), '');
    return this;
  };
  JsElement.prototype.addClass = function (cls) {
    this.__mutate('addClass', '', cls);
    return this;
  };
  JsElement.prototype.removeClass = function (cls) {
    this.__mutate('removeClass', '', cls);
    return this;
  };
  JsElement.prototype.toggleClass = function (cls) {
    if (this.hasClass(String(cls).split(/\s+/)[0] || '')) this.removeClass(cls);
    else this.addClass(cls);
    return this;
  };
  JsElement.prototype.remove = function () {
    this.__mutate('remove', '', '');
    return this;
  };
  JsElement.prototype.empty = function () {
    this.__mutate('empty', '', '');
    return this;
  };
  JsElement.prototype.before = function (html) {
    this.__mutate('before', '', html);
    return this;
  };
  JsElement.prototype.after = function (html) {
    this.__mutate('after', '', html);
    return this;
  };
  JsElement.prototype.replaceWith = function (html) {
    if (html && html.__html !== undefined) html = html.__html;
    this.__mutate('replaceWith', '', html);
    return this;
  };
  JsElement.prototype.append = function (html) {
    if (html && html.__html !== undefined) html = html.__html;
    this.__mutate('append', '', html);
    return this;
  };
  JsElement.prototype.appendChild = function (child) {
    return this.append(child);
  };
  JsElement.prototype.appendText = function (text) {
    this.__mutate('appendText', '', text);
    return this;
  };
  JsElement.prototype.prepend = function (html) {
    if (html && html.__html !== undefined) html = html.__html;
    this.__mutate('prepend', '', html);
    return this;
  };
  JsElement.prototype.prependText = function (text) {
    this.__mutate('prependText', '', text);
    return this;
  };
  JsElement.prototype.wrap = function (html) {
    var depth = Number(N.wrapDepth(String(html == null ? '' : html)) || 0);
    if (this.__mutate('wrap', '', html) && depth > 0) {
      if (!this.__path) this.__path = [];
      for (var i = 0; i < depth; i++) this.__path.push(0);
    }
    return this;
  };
  JsElement.prototype.unwrap = function () {
    this.__mutate('unwrap', '', '');
    return this;
  };
  JsElement.prototype.clone = function () {
    var copy = new JsElement(this.__html);
    copy.__isDocument = this.__isDocument;
    return copy;
  };
  JsElement.prototype.hasAttr = function (name) {
    return this.__docOp('hasAttr', String(name)) === '1';
  };
  JsElement.prototype.id = function () { return this.attr('id'); };
  JsElement.prototype.className = function () { return this.attr('class'); };
  JsElement.prototype.tagName = function () {
    var result = this.__docOp('tagName');
    return result == null ? '' : result;
  };
  JsElement.prototype.title = function () {
    var result = this.__docOp('title');
    return result == null ? '' : result;
  };
  JsElement.prototype.children = function () {
    var contexts = parseJson(this.__docOp('childrenContext'), []);
    return contextsToElements(contexts, this.__owner || this, this.__path || []);
  };
  JsElement.prototype.hasClass = function (cls) {
    return this.__docOp('hasClass', String(cls)) === '1';
  };
  JsElement.prototype.parent = function () {
    var path = this.__path || [];
    if (path.length > 0) return this.__atPath(path.slice(0, -1));
    var ctx = this.__loadContext();
    if (!ctx || !ctx.parent) return null;
    var ancestors = ctx.ancestors || [];
    var parentCtx = {
      html: ctx.parent,
      parent: ancestors.length > 1 ? ancestors[1] : null,
      ancestors: ancestors.slice(1)
    };
    var el = new JsElement(ctx.parent, parentCtx);
    el.__owner = this.__owner || this;
    el.__path = [];
    return el;
  };
  JsElement.prototype.parents = function () {
    var path = this.__path || [];
    var owner = this.__owner || this;
    if (path.length > 0) {
      var out = [];
      var parentPath = path.slice(0, -1);
      while (true) {
        out.push(this.__atPath(parentPath));
        if (parentPath.length === 0) break;
        parentPath = parentPath.slice(0, -1);
      }
      return new JsElements(out);
    }
    var out = [];
    var ctx = this.__loadContext();
    var ancestors = (ctx && ctx.ancestors) || [];
    var basePath = path.slice(0, -1);
    for (var i = 0; i < ancestors.length; i++) {
      var item = new JsElement(ancestors[i], {
        html: ancestors[i],
        parent: i + 1 < ancestors.length ? ancestors[i + 1] : null,
        ancestors: ancestors.slice(i + 1)
      });
      item.__owner = owner;
      item.__path = basePath.slice(0, Math.max(0, basePath.length - i));
      out.push(item);
    }
    return new JsElements(out);
  };
  JsElement.prototype.__siblingPaths = function () {
    var path = this.__path || [];
    if (path.length === 0) return null;
    var parentPath = path.slice(0, -1);
    var parent = this.__atPath(parentPath);
    var contexts = parseJson(parent.__docOp('childrenContext'), []);
    var paths = [];
    for (var i = 0; i < contexts.length; i++) {
      paths.push(parentPath.concat([i]));
    }
    return { index: path[path.length - 1], paths: paths };
  };
  JsElement.prototype.__siblingAt = function (i) {
    var info = this.__siblingPaths();
    if (info) {
      if (i == null || i < 0 || i >= info.paths.length) return null;
      return this.__atPath(info.paths[i]);
    }
    var ctx = this.__loadContext();
    if (!ctx || !ctx.siblings || i == null || i < 0 || i >= ctx.siblings.length) return null;
    var el = new JsElement(ctx.siblings[i], {
      html: ctx.siblings[i],
      parent: ctx.parent == null ? null : ctx.parent,
      ancestors: ctx.ancestors || [],
      siblings: ctx.siblings,
      index: i
    });
    el.__owner = this.__owner || this;
    if ((this.__path || []).length > 0) {
      var path = this.__path.slice(0, -1);
      path.push(i);
      el.__path = path;
    }
    return el;
  };
  JsElement.prototype.__sibling = function (offset) {
    var info = this.__siblingPaths();
    if (info) return this.__siblingAt(info.index + offset);
    var ctx = this.__loadContext();
    if (!ctx || ctx.index == null) return null;
    return this.__siblingAt(ctx.index + offset);
  };
  JsElement.prototype.previousElementSibling = function () { return this.__sibling(-1); };
  JsElement.prototype.nextElementSibling = function () { return this.__sibling(1); };
  JsElement.prototype.firstElementSibling = function () {
    var info = this.__siblingPaths();
    if (info) {
      if (!info.paths.length) return null;
      return this.__siblingAt(0);
    }
    var ctx = this.__loadContext();
    if (!ctx || !ctx.siblings || !ctx.siblings.length) return null;
    return this.__siblingAt(0);
  };
  JsElement.prototype.lastElementSibling = function () {
    var info = this.__siblingPaths();
    if (info) {
      if (!info.paths.length) return null;
      return this.__siblingAt(info.paths.length - 1);
    }
    var ctx = this.__loadContext();
    if (!ctx || !ctx.siblings || !ctx.siblings.length) return null;
    return this.__siblingAt(ctx.siblings.length - 1);
  };
  JsElement.prototype.siblingElements = function () {
    var info = this.__siblingPaths();
    var out = [];
    if (info) {
      for (var i = 0; i < info.paths.length; i++) {
        if (i === info.index) continue;
        out.push(this.__atPath(info.paths[i]));
      }
      return new JsElements(out);
    }
    var ctx = this.__loadContext();
    if (!ctx || !ctx.siblings) return new JsElements(out);
    for (var i = 0; i < ctx.siblings.length; i++) {
      if (i === ctx.index) continue;
      var sibling = this.__siblingAt(i);
      if (sibling) out.push(sibling);
    }
    return new JsElements(out);
  };
  JsElement.prototype.getElementsByTag = function (tag) { return this.__getBy('tag', String(tag), ''); };
  JsElement.prototype.getElementsByClass = function (cls) {
    return this.__getBy('class', '', String(cls));
  };
  JsElement.prototype.getElementById = function (id) {
    return this.__getBy('id', '', String(id)).first();
  };
  JsElement.prototype.getElementsByAttribute = function (key) {
    return this.__getBy('attr', String(key), '');
  };
  JsElement.prototype.getElementsByAttributeStarting = function (prefix) {
    return this.__getBy('attrStarting', String(prefix), '');
  };
  JsElement.prototype.getElementsByAttributeValue = function (key, value) {
    return this.__getBy('attrValue', String(key), String(value));
  };
  JsElement.prototype.getElementsByAttributeValueNot = function (key, value) {
    return this.__getBy('attrValueNot', String(key), String(value));
  };
  JsElement.prototype.getElementsByAttributeValueStarting = function (key, prefix) {
    return this.__getBy('attrValueStarting', String(key), String(prefix));
  };
  JsElement.prototype.getElementsByAttributeValueEnding = function (key, suffix) {
    return this.__getBy('attrValueEnding', String(key), String(suffix));
  };
  JsElement.prototype.getElementsByAttributeValueContaining = function (key, part) {
    return this.__getBy('attrValueContaining', String(key), String(part));
  };
  JsElement.prototype.getElementsByAttributeValueMatching = function (key, pattern) {
    return this.__getBy('attrValueMatching', String(key), String(pattern));
  };
  JsElement.prototype.toString = function () { return this.__html; };
  JsElement.prototype.__toOutput = function () { return this.__html; };
  (function () {
    var stringMethods = [
      'replace', 'replaceAll', 'indexOf', 'lastIndexOf', 'split', 'trim',
      'trimStart', 'trimEnd', 'toLowerCase', 'toUpperCase', 'substring',
      'substr', 'slice', 'startsWith', 'endsWith', 'includes', 'match',
      'search', 'charAt', 'charCodeAt', 'concat'
    ];
    for (var i = 0; i < stringMethods.length; i++) {
      (function (name) {
        if (typeof String.prototype[name] !== 'function') return;
        JsElement.prototype[name] = function () {
          return String.prototype[name].apply(String(this.__html), arguments);
        };
      })(stringMethods[i]);
    }
    Object.defineProperty(JsElement.prototype, 'length', {
      configurable: true,
      get: function () { return this.__html.length; }
    });
  })();

  function JsElements(items) {
    items = items || [];
    for (var i = 0; i < items.length; i++) {
      this[i] = (items[i] && items[i].__isElement) ? items[i] : new JsElement(items[i]);
    }
    Object.defineProperty(this, 'length', {
      value: items.length, writable: true, enumerable: false, configurable: true
    });
  }
  JsElements.prototype.size = function () { return this.length; };
  JsElements.prototype.isEmpty = function () { return this.length === 0; };
  JsElements.prototype.get = function (i) {
    i = Number(i);
    return (i >= 0 && i < this.length) ? this[i] : null;
  };
  JsElements.prototype.eq = function (i) {
    var el = this.get(i);
    return new JsElements(el ? [el] : []);
  };
  JsElements.prototype.first = function () { return this.get(0); };
  JsElements.prototype.last = function () { return this.get(this.length - 1); };
  JsElements.prototype.text = function () {
    var out = [];
    for (var i = 0; i < this.length; i++) {
      var t = String(this[i].text() || '');
      if (t) out.push(t);
    }
    return out.join(' ').replace(/\s+/g, ' ').trim();
  };
  JsElements.prototype.ownText = function () {
    var out = [];
    for (var i = 0; i < this.length; i++) {
      var t = String(this[i].ownText() || '');
      if (t) out.push(t);
    }
    return out.join(' ').trim();
  };
  JsElements.prototype.html = function () {
    var el = this.first();
    return el ? el.html() : '';
  };
  JsElements.prototype.outerHtml = function () {
    var out = [];
    for (var i = 0; i < this.length; i++) out.push(this[i].outerHtml());
    return out.join('\n');
  };
  JsElements.prototype.attr = function (name) {
    for (var i = 0; i < this.length; i++) {
      var value = this[i].attr(name);
      if (value) return value;
    }
    return this.length ? this[0].attr(name) : '';
  };
  JsElements.prototype.hasAttr = function (name) {
    for (var i = 0; i < this.length; i++) if (this[i].hasAttr(name)) return true;
    return false;
  };
  JsElements.prototype.select = function (selector) {
    var out = [];
    for (var i = 0; i < this.length; i++) {
      var selected = this[i].select(selector);
      for (var j = 0; j < selected.length; j++) out.push(selected[j]);
    }
    return new JsElements(out);
  };
  JsElements.prototype.eachText = function () {
    var out = [];
    for (var i = 0; i < this.length; i++) out.push(String(this[i].text() || ''));
    return out;
  };
  JsElements.prototype.toArray = function () {
    var out = [];
    for (var i = 0; i < this.length; i++) out.push(this[i]);
    return out;
  };
  JsElements.prototype.join = function (separator) {
    return this.toArray().join(separator);
  };
  JsElements.prototype.forEach = function (callback, thisArg) {
    for (var i = 0; i < this.length; i++) callback.call(thisArg, this[i], i, this);
  };
  JsElements.prototype.filter = function (callback, thisArg) {
    var out = [];
    for (var i = 0; i < this.length; i++) {
      if (callback.call(thisArg, this[i], i, this)) out.push(this[i]);
    }
    return new JsElements(out);
  };
  JsElements.prototype.map = function (callback, thisArg) {
    var out = [];
    for (var i = 0; i < this.length; i++) out.push(callback.call(thisArg, this[i], i, this));
    return out;
  };
  JsElements.prototype.some = function (callback, thisArg) {
    for (var i = 0; i < this.length; i++) {
      if (callback.call(thisArg, this[i], i, this)) return true;
    }
    return false;
  };
  JsElements.prototype.every = function (callback, thisArg) {
    for (var i = 0; i < this.length; i++) {
      if (!callback.call(thisArg, this[i], i, this)) return false;
    }
    return true;
  };
  JsElements.prototype.find = function (callback, thisArg) {
    for (var i = 0; i < this.length; i++) {
      if (callback.call(thisArg, this[i], i, this)) return this[i];
    }
    return undefined;
  };
  JsElements.prototype.findIndex = function (callback, thisArg) {
    for (var i = 0; i < this.length; i++) {
      if (callback.call(thisArg, this[i], i, this)) return i;
    }
    return -1;
  };
  JsElements.prototype.slice = function (start, end) {
    var len = this.length;
    var begin = start === undefined ? 0 : Number(start);
    var finish = end === undefined ? len : Number(end);
    if (begin < 0) begin = Math.max(len + begin, 0);
    if (finish < 0) finish = Math.max(len + finish, 0);
    begin = Math.min(begin, len);
    finish = Math.min(finish, len);
    var out = [];
    for (var i = begin; i < finish; i++) out.push(this[i]);
    return new JsElements(out);
  };
  JsElements.prototype.concat = function () {
    var out = this.toArray();
    for (var i = 0; i < arguments.length; i++) {
      var arg = arguments[i];
      if (arg && typeof arg.length === 'number' && typeof arg !== 'string') {
        for (var j = 0; j < arg.length; j++) out.push(arg[j]);
      } else out.push(arg);
    }
    return new JsElements(out);
  };
  JsElements.prototype.indexOf = function (item, fromIndex) {
    var start = fromIndex === undefined ? 0 : Number(fromIndex);
    if (start < 0) start = Math.max(this.length + start, 0);
    for (var i = start; i < this.length; i++) if (this[i] === item) return i;
    return -1;
  };
  JsElements.prototype.__mutateAll = function (op, name, value) {
    var items = [];
    for (var i = 0; i < this.length; i++) items.push(this[i]);
    items.sort(function (a, b) {
      var pa = a.__path || [], pb = b.__path || [];
      for (var i = 0; i < Math.min(pa.length, pb.length); i++) {
        if (pa[i] !== pb[i]) return pb[i] - pa[i];
      }
      return pb.length - pa.length;
    });
    for (var j = 0; j < items.length; j++) items[j].__mutate(op, name, value);
    return this;
  };
  JsElements.prototype.attr = function (name, value) {
    if (arguments.length > 1) return this.__mutateAll('attr', String(name), value);
    for (var i = 0; i < this.length; i++) {
      var v = this[i].attr(name);
      if (v) return v;
    }
    return this.length ? this[0].attr(name) : '';
  };
  JsElements.prototype.removeAttr = function (name) {
    return this.__mutateAll('removeAttr', String(name), '');
  };
  JsElements.prototype.addClass = function (cls) {
    return this.__mutateAll('addClass', '', cls);
  };
  JsElements.prototype.removeClass = function (cls) {
    return this.__mutateAll('removeClass', '', cls);
  };
  JsElements.prototype.remove = function () { return this.__mutateAll('remove', '', ''); };
  JsElements.prototype.empty = function () { return this.__mutateAll('empty', '', ''); };
  JsElements.prototype.before = function (html) { return this.__mutateAll('before', '', html); };
  JsElements.prototype.after = function (html) { return this.__mutateAll('after', '', html); };
  JsElements.prototype.replaceWith = function (html) {
    if (html && html.__html !== undefined) html = html.__html;
    return this.__mutateAll('replaceWith', '', html);
  };
  JsElements.prototype.append = function (html) { return this.__mutateAll('append', '', html); };
  JsElements.prototype.appendText = function (text) { return this.__mutateAll('appendText', '', text); };
  JsElements.prototype.prepend = function (html) { return this.__mutateAll('prepend', '', html); };
  JsElements.prototype.text = function (text) {
    if (arguments.length > 0) return this.__mutateAll('text', '', text);
    var out = [];
    for (var i = 0; i < this.length; i++) {
      var t = String(this[i].text() || '');
      if (t) out.push(t);
    }
    return out.join(' ');
  };
  JsElements.prototype.html = function (html) {
    if (arguments.length > 0) return this.__mutateAll('html', '', html);
    var el = this.first();
    return el ? el.html() : '';
  };
  JsElements.prototype.toString = function () { return this.outerHtml(); };
  JsElements.prototype.__toOutput = function () { return this.outerHtml(); };
  JsElements.prototype[Symbol.iterator] = function () {
    var i = 0, self = this;
    return { next: function () { return i < self.length ? { value: self[i++], done: false } : { done: true }; } };
  };
  (function (proto) {
    var names = Object.getOwnPropertyNames(proto);
    for (var i = 0; i < names.length; i++) {
      if (names[i] === 'constructor') continue;
      var desc = Object.getOwnPropertyDescriptor(proto, names[i]);
      if (desc && desc.enumerable) {
        desc.enumerable = false;
        Object.defineProperty(proto, names[i], desc);
      }
    }
  })(JsElements.prototype);

  function __wrapDom(html, docId) { return new JsElement(html, null, docId); }
  globalThis.__wrapDom = __wrapDom;
  globalThis.__wrapDomElements = function (htmls, docIds) {
    var arr = Array.isArray(htmls) ? htmls : parseJson(String(htmls || '[]'), []);
    var ids = Array.isArray(docIds) ? docIds : parseJson(String(docIds || '[]'), []);
    var items = [];
    for (var i = 0; i < arr.length; i++) items.push(new JsElement(String(arr[i]), null, ids[i]));
    return new JsElements(items);
  };
  globalThis.JsElement = JsElement;
  globalThis.JsElements = JsElements;

  globalThis.__engineConvert = function (v) {
    if (v === undefined || v === null) return '';
    if (typeof v === 'string') return v;
    if (typeof v === 'number' || typeof v === 'boolean') return String(v);
    if (typeof v === 'object' && typeof v.__toOutput === 'function') return v.__toOutput();
    if (typeof v === 'object') {
      try { return JSON.stringify(v); } catch (e) { return String(v); }
    }
    return String(v);
  };

  globalThis.__makeStrResponse = function (env) {
    return new StrResponse(env);
  };
  globalThis.__loginCheckOutput = function (v) {
    if (v && typeof v === 'object' && v.__env && typeof v.__env === 'object') {
      return JSON.stringify(v.__env);
    }
    if (v && typeof v === 'object') {
      try { return JSON.stringify(v); } catch (e) { return String(v); }
    }
    if (v === undefined || v === null) return '';
    return String(v);
  };

  function redirectConsole() {
    try {
      console.log = function () { N.log(Array.prototype.join.call(arguments, ' ')); };
      console.error = console.log;
      console.warn = console.log;
      console.info = console.log;
    } catch (e) {}
  }
  redirectConsole();

  function normalizeHeaders(arg) {
    var out = {};
    if (arg === undefined || arg === null) return out;
    if (typeof arg === 'string') {
      var parsed;
      try { parsed = JSON.parse(arg); } catch (e) {
        throw new Error('Invalid request header JSON');
      }
      if (!parsed || typeof parsed !== 'object' || Array.isArray(parsed)) {
        throw new Error('Invalid request header JSON');
      }
      arg = parsed;
    }
    if (typeof arg !== 'object') {
      throw new Error('Request headers must be a map or JSON string');
    }
    if (arg && arg.__m && arg.__order) {
      for (var j = 0; j < arg.__order.length; j++) {
        var hk = arg.__order[j];
        var hv = arg.__m[hk];
        if (hk === null || hk === undefined || hv === null || hv === undefined) {
          throw new Error('Request header names and values cannot be null');
        }
        out[String(hk)] = String(hv);
      }
      return out;
    }
    for (var k in arg) {
      if (Object.prototype.hasOwnProperty.call(arg, k) && k !== '__m' && k !== '__order' && k !== '__bytes' && typeof arg[k] !== 'function') {
        var value = arg[k];
        if (k === null || k === undefined || value === null || value === undefined) {
          throw new Error('Request header names and values cannot be null');
        }
        out[String(k)] = String(value);
      }
    }
    return out;
  }
  function errorText(e) {
    if (e && e.stack) return String(e.stack);
    if (e && e.message) return String(e.message);
    return String(e);
  }
  function browserCall(fn, a, b, c) {
    var env = parseJson(N[fn](String(a == null ? '' : a), String(b == null ? '' : b), String(c == null ? '' : c)), { ok: false, error: 'bad browser response' });
    if (!env.ok) {
      var err = new Error(env.error || 'browser capability failed');
      err.__response = env;
      throw err;
    }
    return env;
  }
  function request(method, url, body, headers) {
    var env = parseJson(N.http(String(method), String(url), body == null ? '' : String(body), JSON.stringify(normalizeHeaders(headers))), { ok: false, error: 'bad response' });
    if (!env.ok) {
      var err = new Error(env.error || 'http failed');
      err.__response = env;
      throw err;
    }
    return env;
  }
  function StrResponse(env) {
    this.__env = env || { ok: true, body: '', url: '', code: 200, headers: {} };
    this.__isStrResponse = true;
  }
  StrResponse.prototype.body = function () { return String(this.__env.body == null ? '' : this.__env.body); };
  StrResponse.prototype.url = function () { return String(this.__env.url || ''); };
  StrResponse.prototype.code = function () { return Number(this.__env.code || 0); };
  StrResponse.prototype.headers = function (name) {
    var headers = this.__env.headers || {};
    if (name !== undefined && name !== null) {
      var list = new ArrayList();
      var needle = String(name).toLowerCase();
      for (var k in headers) {
        if (Object.prototype.hasOwnProperty.call(headers, k) && String(k).toLowerCase() === needle) {
          var raw = String(headers[k] == null ? '' : headers[k]);
          var parts = needle === 'set-cookie' ? raw.split('\n') : [raw];
          for (var i = 0; i < parts.length; i++) {
            if (parts[i] !== '') list.add(parts[i]);
          }
        }
      }
      return list;
    }
    var map = new HashMap();
    for (var k2 in headers) {
      if (Object.prototype.hasOwnProperty.call(headers, k2)) {
        map.put(k2, String(headers[k2] == null ? '' : headers[k2]));
      }
    }
    return map;
  };
  StrResponse.prototype.header = function (name) {
    var headers = this.__env.headers || {};
    for (var k in headers) {
      if (Object.prototype.hasOwnProperty.call(headers, k) && String(k).toLowerCase() === String(name).toLowerCase()) {
        var raw = String(headers[k] == null ? '' : headers[k]);
        if (String(name).toLowerCase() === 'set-cookie') {
          var parts = raw.split('\n');
          return parts[0] || '';
        }
        return raw;
      }
    }
    return '';
  };
  StrResponse.prototype.isSuccessful = function () { return this.code() >= 200 && this.code() < 300; };
  StrResponse.prototype.toString = function () { return this.body(); };
  StrResponse.prototype.__toOutput = function () { return this.body(); };

  function HttpConn(url) {
    this.__url = String(url || '');
    this.__method = 'GET';
    this.__headers = {};
    this.__body = '';
  }
  HttpConn.prototype.header = function (k, v) { this.__headers[String(k)] = String(v); return this; };
  HttpConn.prototype.headers = function (obj) {
    if (obj) for (var k in obj) this.__headers[String(k)] = String(obj[k]);
    return this;
  };
  HttpConn.prototype.cookies = function (obj) {
    if (obj) for (var k in obj) this.header('Cookie', k + '=' + obj[k]);
    return this;
  };
  HttpConn.prototype.method = function (m) { this.__method = String(m).toUpperCase(); return this; };
  HttpConn.prototype.data = function (d) { this.__body = String(d == null ? '' : d); return this; };
  HttpConn.prototype.execute = function () {
    return new StrResponse(request(this.__method, this.__url, this.__body, this.__headers));
  };
  HttpConn.prototype.get = function () {
    this.__method = 'GET';
    return this.execute();
  };
  HttpConn.prototype.post = function () {
    this.__method = 'POST';
    return this.execute();
  };
  HttpConn.prototype.body = function () { return this.execute().body(); };

  function HashMap() { this.__m = {}; this.__order = []; }
  HashMap.prototype.put = function (k, v) {
    k = String(k);
    if (!Object.prototype.hasOwnProperty.call(this.__m, k)) this.__order.push(k);
    this.__m[k] = v;
    return v;
  };
  HashMap.prototype.get = function (k) {
    k = String(k);
    return Object.prototype.hasOwnProperty.call(this.__m, k) ? this.__m[k] : null;
  };
  HashMap.prototype.containsKey = function (k) { return Object.prototype.hasOwnProperty.call(this.__m, String(k)); };
  HashMap.prototype.size = function () { return this.__order.length; };
  HashMap.prototype.isEmpty = function () { return this.__order.length === 0; };
  HashMap.prototype.keySet = function () { return this.__order.slice(); };
  HashMap.prototype.remove = function (k) { k = String(k); var v = this.get(k); delete this.__m[k]; var i = this.__order.indexOf(k); if (i >= 0) this.__order.splice(i, 1); return v; };
  HashMap.prototype.toString = function () { return JSON.stringify(this.__m); };

  function ArrayList() { this.__a = []; }
  ArrayList.prototype.add = function (v) { this.__a.push(v); return true; };
  ArrayList.prototype.get = function (i) { return this.__a[Number(i)]; };
  ArrayList.prototype.size = function () { return this.__a.length; };
  ArrayList.prototype.isEmpty = function () { return this.__a.length === 0; };
  ArrayList.prototype.toArray = function () { return this.__a.slice(); };
  ArrayList.prototype.addAll = function (items) { for (var i = 0; i < items.length; i++) this.__a.push(items[i]); return true; };
  ArrayList.prototype.iterator = function () {
    var i = 0, a = this.__a;
    return { hasNext: function () { return i < a.length; }, next: function () { return a[i++]; } };
  };
  ArrayList.prototype.toString = function () { return JSON.stringify(this.__a); };


  var javaRuntimeLoaded = false;
  var javaRuntimeLoading = false;
  var javaRuntimeValues = {};
  var javaRuntimeBaseline = null;
  function loadJavaRuntime() {
    if (javaRuntimeLoaded) return javaRuntimeValues;
    if (javaRuntimeLoading) return javaRuntimeValues;
    javaRuntimeLoading = true;
    try {
      var core = {
        parseJson: parseJson,
        bytesToString: bytesToString,
        stringToBytes: stringToBytes,
        bytesToHex: bytesToHex,
        hexToBytes: hexToBytes,
        toByteArray: toByteArray,
        toUnsignedArray: toUnsignedArray,
        isByteSequence: isByteSequence,
        SymmetricCrypto: SymmetricCrypto,
        JsElement: JsElement,
        JsElements: JsElements,
        StrResponse: StrResponse,
        HttpConn: HttpConn,
        request: request,
        errorText: errorText,
        normalizeHeaders: normalizeHeaders,
        browserCall: browserCall,
        HashMap: HashMap,
        ArrayList: ArrayList
      };
      globalThis.__shimCore = core;
      try {
        (0, eval)(String(N.javaShimSource()));
      } finally {
        try { delete globalThis.__shimCore; } catch (e) {}
      }
      javaRuntimeLoaded = true;
      if (javaRuntimeBaseline === null) {
        javaRuntimeBaseline = {};
        for (var baselineKey in javaRuntimeValues) {
          if (Object.prototype.hasOwnProperty.call(javaRuntimeValues, baselineKey)) {
            javaRuntimeBaseline[baselineKey] = javaRuntimeValues[baselineKey];
          }
        }
      }
      return javaRuntimeValues;
    } finally {
      javaRuntimeLoading = false;
    }
  }
  function defineLazyRuntimeGlobal(name) {
    try {
      Object.defineProperty(globalThis, name, {
        configurable: true,
        enumerable: true,
        get: function () { return loadJavaRuntime()[name]; },
        set: function (value) { javaRuntimeValues[name] = value; }
      });
    } catch (e) {}
  }
  var lazyRuntimeGlobals = [
    'java', 'JavaImporter', 'Packages', 'infoMap', 'org', 'source',
    'book', 'chapter', 'rssArticle', 'cookie', 'cache', 'Jsoup'
  ];
  for (var lazyIndex = 0; lazyIndex < lazyRuntimeGlobals.length; lazyIndex++) {
    defineLazyRuntimeGlobal(lazyRuntimeGlobals[lazyIndex]);
  }
  globalThis.__engineResetShim = function () {
    if (javaRuntimeBaseline) {
      for (var k in javaRuntimeValues) {
        if (Object.prototype.hasOwnProperty.call(javaRuntimeValues, k) &&
            !Object.prototype.hasOwnProperty.call(javaRuntimeBaseline, k)) {
          try { delete javaRuntimeValues[k]; } catch (e) {}
        }
      }
      for (var k in javaRuntimeBaseline) {
        if (Object.prototype.hasOwnProperty.call(javaRuntimeBaseline, k)) {
          javaRuntimeValues[k] = javaRuntimeBaseline[k];
        }
      }
    }
    if (typeof globalThis.__engineResetJavaMemory === 'function') {
      try { globalThis.__engineResetJavaMemory(); } catch (e) {}
    }
  };

})();
