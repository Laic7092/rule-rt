(function () {
  var N = globalThis.__native || {};
  var core = globalThis.__shimCore || {};

  globalThis.defineSource = function (definition) {
    globalThis.__nativeSourceDef = definition;
    return definition;
  };

  function parseJson(raw, fallback) {
    try { return JSON.parse(String(raw)); } catch (e) { return fallback; }
  }

  function asyncPendingMap() {
    var map = globalThis.__nativeAsyncPending;
    if (!map || typeof map !== 'object') {
      map = {};
      try {
        Object.defineProperty(globalThis, '__nativeAsyncPending', {
          value: map, writable: true, configurable: true
        });
      } catch (e) {
        globalThis.__nativeAsyncPending = map;
      }
    }
    return map;
  }

  globalThis.__nativeSettleAsync = function (id, ok, payload) {
    var map = asyncPendingMap();
    var key = String(id);
    var entry = map[key];
    if (!entry) return;
    delete map[key];
    try {
      if (ok) {
        entry.resolve(wrapResponse(parseJson(payload, {})));
      } else {
        entry.reject(new Error(String(payload == null ? 'request failed' : payload)));
      }
    } catch (e) {
      try { entry.reject(e); } catch (_) {}
    }
  };

  function wrapResponse(response) {
    var env = response || {};
    var isStrResponse = typeof env.body === 'function';
    var body = isStrResponse
      ? String(env.body() == null ? '' : env.body())
      : (env.body == null ? '' : String(env.body));
    var url = isStrResponse
      ? String(typeof env.url === 'function' ? (env.url() || '') : '')
      : (env.url == null ? '' : String(env.url));
    var code = isStrResponse
      ? Number(typeof env.code === 'function' ? env.code() : 0)
      : Number(env.code || 0);
    var headers = (!isStrResponse && env.headers && typeof env.headers === 'object') ? env.headers : {};
    if (isStrResponse && typeof env.headers === 'function') {
      try {
        var map = env.headers();
        if (map && typeof map.keySet === 'function') {
          var keys = map.keySet();
          for (var i = 0; i < keys.length; i++) headers[String(keys[i])] = String(map.get(keys[i]) == null ? '' : map.get(keys[i]));
        }
      } catch (e) {}
    }
    return {
      __env: env,
      __isStrResponse: true,
      __isResponse: true,
      body: body,
      text: body,
      code: code,
      status: code,
      url: url,
      headers: headers,
      header: function (name) {
        if (isStrResponse && typeof env.header === 'function') {
          try { return String(env.header(String(name)) || ''); } catch (e) {}
        }
        var needle = String(name == null ? '' : name).toLowerCase();
        for (var key in headers) {
          if (Object.prototype.hasOwnProperty.call(headers, key) && String(key).toLowerCase() === needle) {
            return headers[key] == null ? '' : String(headers[key]);
          }
        }
        return '';
      },
      json: function () { return JSON.parse(body); }
    };
  }

  function asyncRequest(start) {
    return new Promise(function (resolve, reject) {
      var raw = start();
      var info = parseJson(raw, { ok: false, error: String(raw) });
      if (!info || !info.ok) {
        reject(new Error(String((info && info.error) || 'request failed')));
        return;
      }
      asyncPendingMap()[String(info.id)] = { resolve: resolve, reject: reject };
    });
  }

  function httpRequest(method, url, body, headers) {
    var target = String(url == null ? '' : url);
    var m = String(method || 'GET').toUpperCase();
    var h = headers || {};
    return asyncRequest(function () {
      return N.httpAsync(
        m,
        target,
        body == null ? '' : String(body),
        JSON.stringify(h),
        ''
      );
    });
  }

  function sourceRawVariable() {
    try { return String(source.getVariable() || ''); } catch (e) { return ''; }
  }

  var legado = {
    source: {
      get url() { try { return String(source.getKey() || ''); } catch (e) { return ''; } },
      get name() {
        try { return String((globalThis.__sourceInfo || {}).name || ''); } catch (e) { return ''; }
      },
      get info() { return globalThis.__sourceInfo || {}; }
    },
    http: {
      get: function (url, headers) { return httpRequest('GET', url, '', headers); },
      post: function (url, body, headers) { return httpRequest('POST', url, body, headers); },
      request: function (method, url, body, headers) { return httpRequest(method, url, body, headers); }
    },
    cookies: {
      get: function (url) {
        try { return String(cookie.getCookie(url || String(source.getKey() || '')) || ''); } catch (e) { return ''; }
      },
      set: function (url, value) {
        try { return cookie.setCookie(url || String(source.getKey() || ''), String(value)); } catch (e) { return false; }
      }
    },
    vars: {
      raw: sourceRawVariable,
      get: function (name) {
        var key = String(name == null ? '' : name);
        var value = '';
        try { value = String(source.get(key) || ''); } catch (e) { value = ''; }
        if (value !== '') return value;
        var all = parseJson(sourceRawVariable() || '{}', {});
        if (all && all[key] !== undefined && all[key] !== null) return String(all[key]);
        var info = globalThis.__sourceInfo || {};
        if (info[key] !== undefined && info[key] !== null) return String(info[key]);
        return '';
      },
      set: function (name, value) {
        try { return source.put(String(name == null ? '' : name), String(value == null ? '' : value)); }
        catch (e) { return ''; }
      }
    },
    fetch: function (template, baseUrl) {
      var t = String(template == null ? '' : template);
      var base = String(baseUrl == null ? '' : baseUrl);
      return asyncRequest(function () {
        return N.fetchRuleAsync(t, base);
      });
    },
    render: function (text, baseUrl) {
      return String(N.renderRule(String(text == null ? '' : text), String(baseUrl == null ? '' : baseUrl)));
    },
    resolve: function (value, baseUrl) {
      return String(N.resolveUrl(String(value == null ? '' : value), String(baseUrl == null ? '' : baseUrl)));
    },
    dom: function (html) {
      var doc = Jsoup.parse(String(html == null ? '' : html));
      doc.__isDocument = true;
      return doc;
    },
    rule: function (html, rule, baseUrl) {
      if (rule === undefined || rule === null || String(rule).trim() === '') return '';
      return String(N.ruleString(String(rule), String(html == null ? '' : html), String(baseUrl == null ? '' : baseUrl)));
    },
    ruleList: function (html, rule, baseUrl) {
      if (rule === undefined || rule === null || String(rule).trim() === '') return [];
      return parseJson(
        N.ruleList(String(rule), String(html == null ? '' : html), String(baseUrl == null ? '' : baseUrl)),
        []
      );
    },
    elements: function (html, rule, baseUrl) {
      if (rule === undefined || rule === null || String(rule).trim() === '') return new JsElements([]);
      var list = parseJson(
        N.ruleElements(String(rule), String(html == null ? '' : html), String(baseUrl == null ? '' : baseUrl)),
        []
      );
      return new JsElements(list);
    },
    jsonPath: function (data, path) {
      var raw = typeof data === 'string' ? data : JSON.stringify(data);
      if (N.jsonPath) {
        return parseJson(N.jsonPath(String(raw), String(path == null ? '' : path)), null);
      }
      return parseJson(String(Packages.com.jayway.jsonpath.JsonPath.read(String(raw), String(path == null ? '' : path))), null);
    },
    replace: function (text, replaceRegex, baseUrl) {
      return String(N.replaceRegex(String(text == null ? '' : text), String(replaceRegex == null ? '' : replaceRegex), String(baseUrl == null ? '' : baseUrl)));
    },
    evalScript: function (script, html, baseUrl) {
      return String(N.evalScriptIn(String(script == null ? '' : script), String(html == null ? '' : html), String(baseUrl == null ? '' : baseUrl)));
    },
    encodeURI: function (text, charset) {
      return java.encodeURI(String(text == null ? '' : text), charset ? String(charset) : '');
    },
    log: function (message) {
      try { console.log(String(message == null ? '' : message)); } catch (e) {}
    },
    sleep: function (ms) {
      try { java.sleep(Number(ms) || 0); } catch (e) {}
    }
  };

  globalThis.legado = legado;
  globalThis.ctx = legado;
})();
