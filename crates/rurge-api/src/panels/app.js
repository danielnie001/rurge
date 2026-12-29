"use strict";

const byId = id => document.getElementById(id);
const text = {
  en: {
    title: "Panels", key: "HTTP API key", connect: "Connect", disconnect: "Disconnect",
    show: "Show key", hide: "Hide key", privacy: "Your key stays in memory until you disconnect.",
    reload: "Reload list", refresh: "Refresh", updated: "Last read", loaded: "Panels loaded",
    empty: "This profile has no active [Panel] entries.",
    unauthorized: "Check your API key and try again.", banned: "Too many attempts. Try again later.",
    unavailable: "Could not read panels. Check the connection.", busy: "Refresh in progress. Try again shortly.",
    invalid: "The script returned invalid panel data.", disabled: "Scripting is disabled.",
    missing: "The panel changed. Reload the list.", failed: "Refresh failed. Showing the previous content.",
    timeout: "The script timed out.", refreshed: "Panel refreshed",
  },
  zh: {
    title: "信息面板", key: "HTTP API 密钥", connect: "连接", disconnect: "断开连接",
    show: "显示密钥", hide: "隐藏密钥", privacy: "密钥仅保存在内存中，断开连接后清除。",
    reload: "重新读取", refresh: "刷新", updated: "上次读取", loaded: "面板已加载",
    empty: "当前配置中没有启用的 [Panel] 条目。",
    unauthorized: "请检查 API 密钥后重试。", banned: "尝试次数过多，请稍后再试。",
    unavailable: "无法读取面板，请检查连接。", busy: "刷新中，请稍后重试。",
    invalid: "脚本返回的面板数据无效。", disabled: "脚本功能已关闭。",
    missing: "面板配置已变更，请重新读取列表。", failed: "刷新失败，已保留之前的内容。",
    timeout: "脚本执行超时。", refreshed: "面板已刷新",
  },
};

const circle = "M22 12a10 10 0 1 1-20 0 10 10 0 1 1 20 0Z";
const symbols = {
  globe: circle + " M2 12h20M12 2C6 8 6 16 12 22C18 16 18 8 12 2Z",
  lock: "M5 10h14v11H5z M8 10V7a4 4 0 0 1 8 0v3 M12 15v2",
  arrow: "M4 12h16m-6-6 6 6-6 6",
  refresh: "M20 5v6h-6M4 19v-6h6M4 9a8.5 8.5 0 0 1 16 1M20 15a8.5 8.5 0 0 1-16-1",
  eye: "M2 12Q12-4 22 12Q12 28 2 12ZM15 12a3 3 0 1 1-6 0 3 3 0 1 1 6 0Z",
  good: circle + " M7.5 12l3 3 6-6",
  info: circle + " M12 8v.2M11 12h1v5m-1 0h2",
  error: circle + " M8.5 8.5l7 7m-7 0 7-7",
  alert: "M12 3 1.5 21h21z M12 10v4m0 3v.2",
  "bolt.horizontal.circle.fill": circle + " M5.5 14 13 7.5 12 11h6.5L11 16.5l1-3.5z",
  "bolt.fill": "M14 2 4 14h7l-1 8 10-13h-7z",
  wifi: "M2 8Q12-1 22 8M5 12Q12 6 19 12M8 16Q12 12 16 16M12 20h.1",
  clock: circle + " M12 6v6l4 2",
  "cloud.fill": "M6 19a5 5 0 0 1-1-10 7 7 0 0 1 14 1 4.5 4.5 0 0 1 0 9Z",
  "server.rack": "M3 4h18v6H3z M3 14h18v6H3z M6 7h1m-1 10h1",
};
symbols.hidden = symbols.eye + " M3 3 21 21";
symbols.network = symbols.globe;

function icon(name) {
  if (!Object.hasOwn(symbols, name)) return null;
  const ns = "http://www.w3.org/2000/svg";
  const svg = document.createElementNS(ns, "svg");
  svg.setAttribute("viewBox", "0 0 24 24");
  svg.setAttribute("aria-hidden", "true");
  const path = document.createElementNS(ns, "path");
  path.setAttribute("d", symbols[name]);
  svg.append(path);
  return svg;
}

let language = navigator.language.startsWith("zh") ? "zh" : "en";
let key = "";
let panels = [];
let lastRead;
let request;
let problem = "";
const label = name => text[language][name];
const input = byId("key");

function message(error) {
  switch (error) {
    case "invalid panel result": return label("invalid");
    case "disabled": return label("disabled");
    case "timeout": return label("timeout");
    case "panel refresh busy": return label("busy");
    case "no such panel":
    case "panel has no script": return label("missing");
    default: return label("failed");
  }
}

function element(tag, className, content) {
  const node = document.createElement(tag);
  node.className = className;
  node.textContent = content;
  return node;
}

function card(panel, index) {
  const article = document.createElement("article");
  const heading = element("div", "identity", "");
  const symbol = icon(panel.style || panel.icon);
  if (symbol) {
    if (panel.style) symbol.classList.add(panel.style);
    else if (/^#(?:[a-f\d]{3}|[a-f\d]{6}|[a-f\d]{8})$/i.test(panel["icon-color"])) {
      symbol.style.color = panel["icon-color"];
    }
    heading.append(symbol);
  }
  heading.append(element("h2", "", panel.title));
  article.append(heading, element("p", "content", panel.content));
  if (panel.error) article.append(element("p", "error-message", message(panel.error)));
  const actions = element("div", "actions", "");
  actions.append(element("span", "name", panel.name));
  if (panel.dynamic) {
    const button = element("button", "", label("refresh"));
    button.prepend(icon("refresh"));
    button.setAttribute("aria-label", label("refresh") + " " + panel.name);
    button.addEventListener("click", () => read(index));
    actions.append(button);
  }
  article.append(actions);
  return article;
}

function passwordMode(hidden) {
  input.type = hidden ? "password" : "text";
  byId("reveal").replaceChildren(icon(hidden ? "eye" : "hidden"));
  byId("reveal").setAttribute("aria-label", label(hidden ? "show" : "hide"));
}

function render() {
  const connected = !!key;
  document.documentElement.lang = language === "zh" ? "zh-CN" : "en";
  document.title = label("title") + " · rurge";
  byId("other").textContent = language === "zh" ? "English" : "中文";
  document.querySelectorAll("[data-label]").forEach(node => {
    node.textContent = label(node.dataset.label);
  });
  passwordMode(input.type === "password");
  byId("entry").hidden = connected;
  byId("disconnect").hidden = byId("dashboard").hidden = !connected;
  byId("auth-error").textContent = !connected && problem ? label(problem) : "";
  byId("notice").textContent = connected && problem ? label(problem) : "";
  byId("empty").hidden = panels.length > 0;
  byId("stamp").textContent = lastRead ? label("updated") + " " + lastRead.toLocaleTimeString(language) : "";
  byId("panels").replaceChildren(...panels.map(card));
}

function busy(active, index) {
  input.disabled = byId("connect").disabled = byId("reload").disabled = active;
  byId("language").disabled = active;
  byId("reload").setAttribute("aria-busy", String(active && index === undefined));
  document.querySelectorAll("article").forEach((node, i) => {
    const button = node.querySelector("button");
    if (!button) return;
    button.disabled = active;
    button.setAttribute("aria-busy", String(active && i === index));
  });
}

function disconnect(reason = "") {
  request?.abort();
  request = null;
  key = input.value = "";
  panels = [];
  lastRead = undefined;
  byId("status").textContent = "";
  problem = reason;
  passwordMode(true);
  render();
  busy(false);
  input.focus();
}

async function read(index) {
  if (request) return;
  const controller = new AbortController();
  request = controller;
  const panel = panels[index];
  const connecting = !key;
  const candidate = key || input.value;
  busy(true, index);
  byId("status").textContent = "";
  problem = "";
  try {
    const options = {
      headers: { "X-Key": candidate }, mode: "same-origin", credentials: "omit",
      cache: "no-store", redirect: "error", signal: controller.signal,
    };
    if (panel) {
      options.method = "POST";
      options.headers["Content-Type"] = "application/json";
      options.body = JSON.stringify({ panel_name: panel.name });
    }
    const response = await fetch(panel ? "/v1/panels/refresh" : "/v1/panels", options);
    const data = await response.json();
    if (controller.signal.aborted) return;
    if (response.status === 401 || response.status === 403) {
      disconnect(response.status === 401 ? "unauthorized" : "banned");
      return;
    }
    if (panel) {
      if (response.ok) panels[index] = data;
      else panel.error = data.error || "failed";
      byId("status").textContent = panel.name + " " + (response.ok ? label("refreshed") : message(panel.error));
    } else {
      if (!response.ok || !Array.isArray(data.panels)) throw Error();
      key = candidate;
      input.value = "";
      passwordMode(true);
      panels = data.panels;
      lastRead = new Date();
      byId("status").textContent = label("loaded");
    }
  } catch {
    if (!controller.signal.aborted) problem = "unavailable";
  } finally {
    if (request === controller) {
      request = null;
      render();
      busy(false);
      if (connecting) (key ? byId("title") : input).focus();
      else if (panel) byId("panels").children[index].querySelector("button")?.focus({ preventScroll: true });
    }
  }
}

byId("host").textContent = location.host;
document.querySelectorAll("[data-symbol]").forEach(node => node.replaceWith(icon(node.dataset.symbol)));
byId("login").addEventListener("submit", event => {
  event.preventDefault();
  read();
});
byId("reveal").addEventListener("click", () => passwordMode(input.type === "text"));
byId("disconnect").addEventListener("click", () => disconnect());
byId("reload").addEventListener("click", () => read());
byId("language").addEventListener("click", () => {
  language = language === "zh" ? "en" : "zh";
  render();
});
document.addEventListener("visibilitychange", () => {
  if (!document.hidden && key) read();
});
window.addEventListener("pagehide", () => disconnect());
render();
