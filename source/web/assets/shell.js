"use strict";

const root = document.documentElement;
const rail = document.querySelector("#leftbar");
const railToggle = document.querySelector("#rail-toggle");
const themeToggle = document.querySelector("#theme-toggle");
const account = document.querySelector(".account");
const mobile = window.matchMedia("(max-width: 700px)");
const systemDark = window.matchMedia("(prefers-color-scheme: dark)");

function loadPreference(key) {
  try {
    return window.localStorage.getItem(key);
  } catch {
    return null;
  }
}

function savePreference(key, value) {
  try {
    window.localStorage.setItem(key, value);
  } catch {
    // The chosen state still applies for this page when storage is disabled.
  }
}

function setTheme() {
  const dark = root.dataset.theme === "dark" ||
    (root.dataset.theme === "auto" && systemDark.matches);
  const label = dark ? "Включить светлую тему" : "Включить тёмную тему";
  themeToggle.setAttribute("aria-label", label);
  themeToggle.title = label;
  return dark;
}

function syncRail() {
  const expanded = mobile.matches
    ? root.classList.contains("rail-open")
    : !root.classList.contains("rail-compact");
  const label = expanded ? "Свернуть меню" : "Открыть меню";
  railToggle.setAttribute("aria-expanded", String(expanded));
  railToggle.setAttribute("aria-label", label);
  railToggle.title = label;
}

function closeMobileRail(returnFocus = false) {
  if (!root.classList.contains("rail-open")) return;
  root.classList.remove("rail-open");
  syncRail();
  if (returnFocus) railToggle.focus();
}

const theme = loadPreference("nexus.theme");
if (theme === "light" || theme === "dark") root.dataset.theme = theme;
root.classList.toggle("rail-compact", loadPreference("nexus.rail") === "compact");
root.classList.add("js");

setTheme();
syncRail();
themeToggle.hidden = false;
railToggle.hidden = false;

themeToggle.addEventListener("click", () => {
  root.dataset.theme = setTheme() ? "light" : "dark";
  savePreference("nexus.theme", root.dataset.theme);
  setTheme();
});
systemDark.addEventListener("change", setTheme);

railToggle.addEventListener("click", () => {
  if (mobile.matches) {
    const open = root.classList.toggle("rail-open");
    if (open) rail.querySelector("a")?.focus();
  } else {
    const compact = root.classList.toggle("rail-compact");
    savePreference("nexus.rail", compact ? "compact" : "expanded");
  }
  syncRail();
});

mobile.addEventListener("change", () => {
  closeMobileRail();
  syncRail();
});

document.addEventListener("pointerdown", event => {
  if (!rail.contains(event.target) && !railToggle.contains(event.target)) closeMobileRail();
  if (account?.open && !account.contains(event.target)) account.open = false;
});

document.addEventListener("keydown", event => {
  if (event.key !== "Escape") return;
  if (account?.open) {
    account.open = false;
    account.querySelector("summary")?.focus();
    return;
  }
  closeMobileRail(true);
});
