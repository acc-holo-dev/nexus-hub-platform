const menu = document.getElementById("menu");
const sections = document.getElementById("sections");
const narrow = matchMedia("(max-width: 46rem)");
const theme = document.getElementById("theme");

function expand(open) {
  menu.setAttribute("aria-expanded", String(open));
  sections.hidden = !open;
}
function setDark(dark) {
  document.documentElement.dataset.theme = dark ? "dark" : "light";
  theme.setAttribute("aria-pressed", String(dark));
}

let dark = matchMedia("(prefers-color-scheme: dark)").matches;
try {
  const saved = localStorage.getItem("nexus.theme");
  if (saved) dark = saved === "dark";
} catch { /* Хранилище браузера отключено. */ }
setDark(dark);
theme.hidden = false;
theme.addEventListener("click", () => {
  setDark(document.documentElement.dataset.theme !== "dark");
  try { localStorage.setItem("nexus.theme", document.documentElement.dataset.theme); }
  catch { /* Тема сохранится до перехода на другую страницу. */ }
});

menu.hidden = false;
expand(!narrow.matches);
narrow.addEventListener("change", () => {
  if (narrow.matches && sections.contains(document.activeElement)) menu.focus();
  expand(!narrow.matches);
});
menu.addEventListener("click", () => {
  expand(sections.hidden);
  if (!sections.hidden) sections.querySelector("a").focus();
});
document.addEventListener("keydown", event => {
  if (event.key === "Escape" && !sections.hidden &&
      (narrow.matches || sections.contains(document.activeElement))) {
    expand(false);
    menu.focus();
  }
});
