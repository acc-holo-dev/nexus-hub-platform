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
restoreMenu();
narrow.addEventListener("change", () => {
  if (narrow.matches && sections.contains(document.activeElement)) menu.focus();
  restoreMenu();
});
menu.addEventListener("click", () => {
  expand(sections.hidden);
  if (!narrow.matches) {
    try { localStorage.setItem("nexus.sidebar", sections.hidden ? "closed" : "open"); } catch { /* Недоступно в приватном режиме. */ }
  }
  if (!sections.hidden) sections.querySelector("a").focus();
});
document.addEventListener("keydown", event => {
  if (!finder.open && event.key === "Escape" && !sections.hidden &&
      (narrow.matches || sections.contains(document.activeElement))) {
    expand(false);
    menu.focus();
  }
});

function restoreMenu() {
  let open = true;
  try { open = localStorage.getItem("nexus.sidebar") !== "closed"; }
  catch { /* Используем исходное состояние. */ }
  expand(!narrow.matches && open);
}

// В поиск попадают только доступные текущему пользователю ссылки.
const jump = document.getElementById("jump");
const finder = document.getElementById("finder");
const query = document.getElementById("query");
const matches = document.getElementById("matches");
function filterSections() {
  const term = query.value.trim().toLocaleLowerCase();
  matches.replaceChildren();
  for (const link of sections.querySelectorAll("a")) {
    if (link.textContent.toLocaleLowerCase().includes(term)) matches.append(link.cloneNode(true));
  }
  finder.querySelector("p").hidden = !!matches.childElementCount;
}
function findSection() {
  query.value = "";
  filterSections();
  finder.showModal();
}
if (typeof finder.showModal === "function") {
  jump.hidden = false;
  jump.addEventListener("click", findSection);
  query.addEventListener("input", filterSections);
  query.addEventListener("keydown", event => {
    if (event.key === "Enter" && !event.isComposing) matches.querySelector("a")?.click();
  });
  document.getElementById("close").addEventListener("click", () => finder.close());
  document.addEventListener("keydown", event => {
    if ((event.ctrlKey || event.metaKey) && event.code === "KeyK") {
      event.preventDefault();
      if (!finder.open) findSection();
    }
  });
}

// Ссылки открывают исходное изображение без JavaScript.
const gallery = document.querySelector(".gallery");
if (gallery) {
  const poster = document.querySelector(".artwork img.poster");
  gallery.addEventListener("click", event => {
    const link = event.target.closest("a");
    if (!link || !poster || event.ctrlKey || event.metaKey || event.shiftKey || event.altKey) return;
    event.preventDefault();
    poster.src = link.href;
    poster.alt = link.querySelector("img").alt;
    for (const item of gallery.querySelectorAll("a")) {
      if (item === link) item.setAttribute("aria-current", "true");
      else item.removeAttribute("aria-current");
    }
  });
}
