// Native rule-rt book source: zxcs.zip (file / TXT download source).
defineSource({
  meta: {
    name: "知轩藏书",
    url: "https://zxcs.zip",
    type: "file",
    group: "下载站, TXT",
    explore: [
      { title: "下载榜", url: "/rank/topdownload?page={{page}}" },
      { title: "仙草榜", url: "/rank/toppraise?page={{page}}" },
      { title: "书荒推书", url: "/recommend?page={{page}}" },
      { title: "玄幻魔法", url: "/category/玄幻魔法?page={{page}}" },
      { title: "武侠", url: "/category/武侠?page={{page}}" },
      { title: "仙侠", url: "/category/仙侠?page={{page}}" },
      { title: "都市", url: "/category/都市?page={{page}}" },
      { title: "历史", url: "/category/历史?page={{page}}" },
      { title: "科幻", url: "/category/科幻?page={{page}}" },
      { title: "灵异", url: "/category/灵异?page={{page}}" }
    ],
    description: [
      "文件型书源：没有章节，bookInfo 返回 TXT 直链 downloadUrls（每行 名称::URL）。",
      "站点按 UA 反爬，引擎默认 Chrome UA 不受影响。"
    ].join("\n")
  },
  variables: [],
  capabilities: ["search", "explore", "info"],

  async search(keyword, page) {
    const url = "/search?q=" + encodeURIComponent(String(keyword || "")) + "&page=" + (page || 1);
    const res = await legado.fetch(url, "");
    return parseList(res.body, res.url);
  },

  async explore(page, category) {
    const template = String(category || "/rank/topdownload?page={{page}}");
    const res = await legado.fetch(template, "");
    return parseList(res.body, res.url);
  },

  async bookInfo(bookUrl) {
    const res = await legado.fetch(bookUrl, "");
    const h = String(res.body || "");
    const base = res.url || bookUrl;
    const name = (h.match(/<h2[^>]*>[\s\S]*?<a[^>]*>([\s\S]*?)<\/a>/) || [])[1] || "";
    const author = (h.match(/【作者】[：:]\s*([\s\S]*?)<\/p>/) || [])[1] || "";
    const intro = (h.match(/【内容简介】[：:][\s\S]*?<br\s*\/?>([\s\S]*?)<\/p>/) || [])[1] || "";
    const kind = (h.match(/【分类】[：:][\s\S]*?<a[^>]*>([\s\S]*?)<\/a>/) || [])[1] || "";
    const wordCount = (h.match(/【字数】[：:]\s*(\d+)/) || [])[1] || "";
    const cover = (h.match(/<img[^>]+src="([^"]*\/images\/cover\/[^"]+)"/) || [])[1] || "";
    const updateTime = (h.match(/<time[^>]*datetime="([^"]+)"/) || [])[1] || "";
    const dl = h.match(/href="(https?:\/\/download\.zxcs\.zip\/[^"]+)"/);
    return {
      name: cleanTitle(name),
      author: stripTags(author),
      bookUrl: bookUrl,
      coverUrl: cover ? legado.resolve(cover, base) : "",
      intro: stripTags(intro),
      kind: stripTags(kind),
      wordCount: wordCount,
      updateTime: updateTime,
      downloadUrls: dl ? ("TXT::" + decodeEntities(dl[1])) : ""
    };
  }
});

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

function cleanTitle(raw) {
  const s = decodeEntities(String(raw == null ? "" : raw)).trim();
  const m = s.match(/^《([\s\S]*?)》/);
  if (m) return m[1].trim();
  const at = s.indexOf("作者");
  if (at > 0) return s.slice(0, at).trim();
  return s.replace(/[（(][^）)]*[）)]\s*$/, "").replace(/^《|》.*$/g, "").trim();
}

function parseList(html, baseUrl) {
  const text = String(html || "");
  const chunks = text.split(/<mio-tile[\s>]/);
  const out = [];
  for (let i = 1; i < chunks.length; i++) {
    const c = chunks[i];
    const link = c.match(/<a[^>]+href="([^"]*\/book\/\d+\.html[^"]*)"/);
    const titleRaw = (c.match(/<h3[^>]*>[\s\S]*?<span[^>]*>([\s\S]*?)<\/span>/) || [])[1] || "";
    const name = cleanTitle(titleRaw);
    const author = (String(titleRaw).match(/作者[：:]\s*([\s\S]*)$/) || [])[1] || "";
    if (!link || !name) continue;
    const intro = (c.match(/<p[^>]*class="[^"]*tile-description[^"]*"[^>]*>([\s\S]*?)<\/p>/) || [])[1] || "";
    const cover = (c.match(/<img[^>]+src="([^"]+)"/) || [])[1] || "";
    const updateTime = (c.match(/<time[^>]*datetime="([^"]+)"/) || [])[1] || "";
    out.push({
      name: name,
      author: decodeEntities(String(author)).trim(),
      bookUrl: legado.resolve(link[1], baseUrl),
      coverUrl: cover ? legado.resolve(cover, baseUrl) : "",
      intro: stripTags(intro),
      updateTime: updateTime
    });
  }
  return out;
}
