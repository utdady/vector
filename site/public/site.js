const RELEASES_URL = "https://api.github.com/repos/utdady/vector/releases?per_page=20";
const RELEASES_PAGE = "https://github.com/utdady/vector/releases";
const REPO_PREFIX = "https://github.com/utdady/vector";

function isRepoUrl(url) {
  return (
    url === REPO_PREFIX ||
    url.startsWith(REPO_PREFIX + "/") ||
    url.startsWith(REPO_PREFIX + "?") ||
    url.startsWith(REPO_PREFIX + "#")
  );
}

function formatDate(value) {
  const date = new Date(value);
  if (Number.isNaN(date.getTime())) return "";
  return new Intl.DateTimeFormat("en", {
    year: "numeric",
    month: "short",
    day: "numeric",
    timeZone: "UTC",
  }).format(date);
}

function appendInline(parent, text) {
  const pattern = /(\[[^\]]+\]\(https:\/\/[^)]+\)|\*\*[^*]+\*\*|`[^`]+`|https:\/\/[^\s]+)/g;
  let cursor = 0;
  for (const match of text.matchAll(pattern)) {
    if (match.index > cursor) parent.append(text.slice(cursor, match.index));
    const token = match[0];
    const markdownLink = token.match(/^\[([^\]]+)\]\((https:\/\/[^)]+)\)$/);
    if (markdownLink && isRepoUrl(markdownLink[2])) {
      const link = document.createElement("a");
      link.href = markdownLink[2];
      link.textContent = markdownLink[1];
      parent.append(link);
    } else if (token.startsWith("**") && token.endsWith("**")) {
      const strong = document.createElement("strong");
      strong.textContent = token.slice(2, -2);
      parent.append(strong);
    } else if (token.startsWith("`") && token.endsWith("`")) {
      const code = document.createElement("code");
      code.textContent = token.slice(1, -1);
      parent.append(code);
    } else if (token.startsWith(REPO_PREFIX)) {
      const href = token.replace(/[),.;]+$/, "");
      if (isRepoUrl(href)) {
        const link = document.createElement("a");
        link.href = href;
        link.textContent = href.replaceAll("/", "/\u200b");
        parent.append(link);
        if (href.length < token.length) parent.append(token.slice(href.length));
      } else {
        parent.append(token);
      }
    } else {
      parent.append(token);
    }
    cursor = match.index + token.length;
  }
  if (cursor < text.length) parent.append(text.slice(cursor));
}

function renderNotes(body) {
  const root = document.createElement("div");
  root.className = "notes";
  const text = (body || "").trim();
  if (!text) {
    const empty = document.createElement("p");
    empty.textContent = "No notes were published for this release.";
    root.append(empty);
    return root;
  }

  let list = null;
  for (const rawLine of text.split(/\r?\n/)) {
    const line = rawLine.trim();
    if (!line) {
      list = null;
      continue;
    }
    if (line.startsWith("- ")) {
      if (!list) {
        list = document.createElement("ul");
        root.append(list);
      }
      const item = document.createElement("li");
      appendInline(item, line.slice(2));
      list.append(item);
      continue;
    }
    list = null;
    if (/^#{1,3}\s+/.test(line)) {
      const heading = document.createElement("h3");
      appendInline(heading, line.replace(/^#{1,3}\s+/, ""));
      root.append(heading);
      continue;
    }
    const paragraph = document.createElement("p");
    appendInline(paragraph, line);
    root.append(paragraph);
  }
  return root;
}

async function loadLatestVersion() {
  const target = document.querySelector("[data-latest-version]");
  if (!target) return;
  try {
    const response = await fetch("https://api.github.com/repos/utdady/vector/releases/latest");
    if (!response.ok) throw new Error("latest release unavailable");
    const release = await response.json();
    if (release.tag_name) target.textContent = release.tag_name;
  } catch (_error) {
    // Keep the tag already written in the HTML.
  }
}

async function loadChangelog() {
  const root = document.querySelector("[data-changelog]");
  if (!root) return;
  try {
    let response = await fetch(RELEASES_URL);
    if (!response.ok) {
      await new Promise((resolve) => setTimeout(resolve, 800));
      response = await fetch(RELEASES_URL);
    }
    if (!response.ok) throw new Error("releases unavailable");
    const releases = (await response.json()).filter((release) => !release.draft);
    if (!releases.length) {
      root.innerHTML = `<p class="status">No published releases yet. See <a href="${RELEASES_PAGE}">GitHub Releases</a>.</p>`;
      return;
    }
    root.replaceChildren(
      ...releases.map((release) => {
        const article = document.createElement("article");
        article.className = "release";
        const heading = release.name || release.tag_name || "Release";
        const label = release.prerelease ? "Pre-release" : "Release";
        article.innerHTML = `
          <div class="release-head">
            <h2></h2>
            <p class="meta"></p>
          </div>
          <p><a class="release-link"></a></p>
        `;
        article.querySelector("h2").textContent = heading;
        article.querySelector(".meta").textContent = `${label} · ${formatDate(release.published_at)}`;
        article.insertBefore(renderNotes(release.body), article.lastElementChild);
        const link = article.querySelector(".release-link");
        link.href = isRepoUrl(release.html_url || "") ? release.html_url : RELEASES_PAGE;
        link.textContent = "Release page";
        return article;
      }),
    );
  } catch (_error) {
    root.innerHTML = `<p class="status">The release list could not be loaded. See <a href="${RELEASES_PAGE}">GitHub Releases</a>.</p>`;
  }
}

async function submitWaitlist(form) {
  const status = document.querySelector("[data-waitlist-status]");
  const email = form.querySelector("[name=email]");
  const company = form.querySelector("[name=company]");
  if (!email) return;
  if (status) {
    status.hidden = false;
    status.textContent = "Saving…";
  }
  try {
    const response = await fetch("/api/waitlist", {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({
        email: email.value,
        company: company ? company.value : "",
      }),
    });
    const result = await response.json().catch(() => ({}));
    if (!response.ok) throw new Error(result.error || "Could not save that email.");
    form.reset();
    if (status) status.textContent = "Thanks. We will write if Mac, phone, or sync ships.";
  } catch (error) {
    if (status) status.textContent = error.message || "Could not save that email.";
  }
}

function bindWaitlist() {
  const form = document.querySelector("[data-waitlist]");
  if (!form) return;
  form.addEventListener("submit", (event) => {
    event.preventDefault();
    submitWaitlist(form);
  });
}

loadLatestVersion();
loadChangelog();
bindWaitlist();
