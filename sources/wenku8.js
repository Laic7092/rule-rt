// Native rule-rt book source: wenku8.net (轻小说文库).
defineSource({
  meta: {
    name: "轻小说文库 (wenku8)",
    url: "https://www.wenku8.net",
    type: "text",
    group: "轻小说, 在线, 需登录",
    header: { "Sec-Fetch-Site": "none" },
    loginUrl: "https://www.wenku8.net/login.php",
    explore: [
      { title: "轻小说列表", url: "/modules/article/articlelist.php?page={{page}}" },
      { title: "完结全本", url: "/modules/article/articlelist.php?fullflag=1&page={{page}}" },
      { title: "热门", url: "/modules/article/toplist.php?sort=allvisit&page={{page}}" },
      { title: "动画化", url: "/modules/article/toplist.php?sort=anime&page={{page}}" },
      { title: "今日更新", url: "/modules/article/toplist.php?sort=lastupdate&page={{page}}" },
      { title: "新书一览", url: "/modules/article/toplist.php?sort=postdate&page={{page}}" }
    ],
    description: [
      "轻小说文库：搜索/发现需登录，详情/目录/正文免登录；TXT 下载（GBK/UTF-8）也不需要登录。",
      "header 里的 Sec-Fetch-Site 是过 Cloudflare 的关键。"
    ].join("\n")
  },
  variables: [
    { name: "wenku8_user", label: "账号", description: "登录邮箱/用户名", required: true },
    { name: "wenku8_pass", label: "密码", description: "登录密码", required: true, secret: true }
  ],
  capabilities: ["search", "explore", "info", "toc", "content", "login"],

  async login() {
    if (loggedIn()) return true;
    const user = legado.vars.get("wenku8_user");
    const pass = legado.vars.get("wenku8_pass");
    if (!user || !pass) {
      throw new Error("轻小说文库需要登录：先设置书源变量 wenku8_user / wenku8_pass");
    }
    const body = "username=" + encodeURIComponent(user) +
      "&password=" + encodeURIComponent(pass) +
      "&usecookie=315360000&action=login&submit=" + encodeURIComponent("登录");
    const res = await legado.http.post(BASE + "/login.php?do=submit", body, {
      "Referer": BASE + "/login.php",
      "Content-Type": "application/x-www-form-urlencoded"
    });
    if (!loggedIn()) {
      throw new Error("轻小说文库登录失败（HTTP " + res.code + "）：检查 wenku8_user / wenku8_pass");
    }
    return true;
  },

  async search(keyword, page) {
    await this.login();
    const enc = legado.encodeURI(String(keyword || ""), "GBK");
    const url = BASE + "/modules/article/search.php?searchtype=articlename&searchkey=" +
      enc + "&page=" + (page || 1);
    const res = await legado.http.get(url);
    return parseList(res.body);
  },

  async explore(page, category) {
    await this.login();
    const template = String(category || "/modules/article/articlelist.php?page={{page}}");
    const res = await legado.fetch(template, "");
    return parseList(res.body);
  },

  async bookInfo(bookUrl) {
    const res = await legado.fetch(bookUrl, "");
    const h = String(res.body || "");
    const base = res.url || bookUrl;
    const contentStart = h.indexOf('<div id="content">');
    const scope = contentStart >= 0 ? h.slice(contentStart) : h;
    const name = (scope.match(/<b>([\s\S]*?)<\/b>/) || [])[1] || "";
    const author = (h.match(/小说作者[：:]\s*([\s\S]*?)<\/td>/) || [])[1] || "";
    const kind = (h.match(/文库分类[：:]\s*([\s\S]*?)<\/td>/) || [])[1] || "";
    const intro = (h.match(/内容简介[：:]<\/span>[\s\S]*?<span[^>]*>([\s\S]*?)<\/span>/) || [])[1] || "";
    const lastChapter = (h.match(/最近章节[：:][\s\S]*?<a[^>]*>([\s\S]*?)<\/a>/) || [])[1] || "";
    const updateTime = (h.match(/最后更新[：:]\s*([\d-]+)/) || [])[1] || "";
    const wordCount = (h.match(/全文长度[：:]\s*(\d+)/) || [])[1] || "";
    const cover = (scope.match(/<img[^>]+src="([^"]+)"/) || [])[1] || "";
    const tocMatch = h.match(/\/novel\/(\d+)\/(\d+)\//);
    const tocUrl = tocMatch ? (BASE + "/novel/" + tocMatch[1] + "/" + tocMatch[2] + "/index.htm") : bookUrl;
    const idMatch = String(bookUrl).match(/\/book\/(\d+)\.htm/);
    const downloadUrls = idMatch
      ? "简体(G)::https://dl.wenku8.com/down.php?type=txt&node=1&id=" + idMatch[1] + "\n" +
        "简体(U)::https://dl.wenku8.com/down.php?type=utf8&node=1&id=" + idMatch[1]
      : "";
    return {
      name: stripTags(name),
      author: stripTags(author),
      bookUrl: bookUrl,
      coverUrl: cover ? legado.resolve(cover, base) : "",
      tocUrl: tocUrl,
      intro: decodeEntities(intro).trim(),
      kind: stripTags(kind),
      lastChapter: stripTags(lastChapter),
      updateTime: updateTime,
      wordCount: wordCount,
      downloadUrls: downloadUrls
    };
  },

  async chapterList(tocUrl) {
    let next = String(tocUrl || "");
    const chapters = [];
    const seenPages = {};
    const seenUrls = {};
    while (next && !seenPages[next] && Object.keys(seenPages).length < 40) {
      seenPages[next] = true;
      const res = await legado.fetch(next, "");
      const html = String(res.body || "");
      const pageUrl = res.url || next;
      const cellRe = /<td[^>]*class="ccss"[^>]*>([\s\S]*?)<\/td>/gi;
      let m;
      while ((m = cellRe.exec(html)) !== null) {
        const link = m[1].match(/<a[^>]+href="([^"]+)"[^>]*>([\s\S]*?)<\/a>/i);
        if (!link) continue;
        const url = legado.resolve(link[1], pageUrl);
        if (!url || seenUrls[url]) continue;
        seenUrls[url] = true;
        chapters.push({ title: stripTags(link[2]), url: url });
      }
      const nextLink = html.match(/<a[^>]+href="([^"]+)"[^>]*>[^<]*下一页[^<]*<\/a>/i);
      next = nextLink ? legado.resolve(nextLink[1], pageUrl) : "";
    }
    return chapters;
  },

  async chapterContent(chapterUrl) {
    const res = await legado.fetch(chapterUrl, "");
    const html = String(res.body || "");
    const doc = legado.dom(html);
    const content = doc.select("div#content").first();
    if (content) {
      content.select("ul#contentdp").remove();
      content.select("script").remove();
      return content.html().trim();
    }
    return legado.rule(html, "div#content@html", res.url).trim();
  }
});

const BASE = "https://www.wenku8.net";

function decodeEntities(s) {
  return String(s == null ? "" : s)
    .replace(/&amp;/g, "&")
    .replace(/&lt;/g, "<")
    .replace(/&gt;/g, ">")
    .replace(/&quot;/g, '"')
    .replace(/&#39;|&apos;/g, "'")
    .replace(/&nbsp;/g, " ")
    .replace(/&#(\d+);/g, function (_, n) { return String.fromCharCode(Number(n)); });
}

function stripTags(s) {
  return decodeEntities(String(s == null ? "" : s).replace(/<[^>]+>/g, " ")).replace(/\s+/g, " ").trim();
}

function cookieOf(name) {
  const all = legado.cookies.get(BASE + "/");
  const m = String(all).match(new RegExp("(?:^|;\\s*)" + name + "=([^;]*)"));
  return m ? m[1] : "";
}

function loggedIn() {
  return !!(cookieOf("jieqiUserInfo") || cookieOf("jieqiUserName"));
}

function parseList(html) {
  const chunks = String(html || "").split(/<div style="width:373px/);
  const out = [];
  for (let i = 1; i < chunks.length; i++) {
    const c = chunks[i];
    const u = (c.match(/<b><a[^>]+href="([^"]+)"/i) || [])[1];
    const n = (c.match(/<b><a[^>]+title="([^"]+)"/i) || [])[1] ||
      (c.match(/<b><a[^>]*>([\s\S]*?)<\/a><\/b>/i) || [])[1];
    if (!u || !n) continue;
    const meta = (c.match(/作者[:：]([\s\S]*?)<\/p>/i) || [])[1] || "";
    const author = (meta.split("/")[0] || "").trim();
    const kind = (meta.match(/分类[:：]\s*([^\/]*)/i) || [])[1] || "";
    const upd = (c.match(/更新[:：]\s*([\d-]+)/i) || [])[1] || "";
    const words = (c.match(/字数[:：]\s*([^\/<]*)/i) || [])[1] || "";
    const intro = (c.match(/简介[:：]([\s\S]*?)<\/p>/i) || [])[1] || "";
    const cover = (c.match(/<img[^>]+src="([^"]+)"/i) || [])[1] || "";
    out.push({
      name: stripTags(n),
      author: decodeEntities(author).trim(),
      bookUrl: legado.resolve(u, BASE + "/"),
      coverUrl: cover ? legado.resolve(cover, BASE + "/") : "",
      intro: stripTags(intro),
      kind: decodeEntities(kind).trim(),
      wordCount: decodeEntities(words).trim(),
      updateTime: decodeEntities(upd).trim()
    });
  }
  return out;
}
