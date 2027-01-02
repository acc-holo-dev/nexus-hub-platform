(() => {
  let feed = document.querySelector("[data-notification-feed]");
  const status = document.querySelector("[data-live-status]");
  if (!feed || !status || !window.EventSource) return;

  const source = new EventSource(feed.dataset.stream);
  let queued = false;
  let refreshing = false;
  let ended = false;
  let retry;

  function setStatus(message) {
    status.hidden = false;
    status.textContent = message;
  }

  function stop(message) {
    ended = true;
    source.close();
    window.clearTimeout(retry);
    setStatus(message);
  }

  async function refresh() {
    if (ended || refreshing || !queued || feed.contains(document.activeElement)) return;
    window.clearTimeout(retry);
    retry = undefined;
    queued = false;
    refreshing = true;
    try {
      const response = await fetch(window.location.href, {
        credentials: "same-origin", redirect: "manual", cache: "no-store",
        headers: { "X-Nexus-Live": "1" },
      });
      if ([401, 403, 404].includes(response.status) || response.type === "opaqueredirect") {
        stop("Сеанс завершён. Откройте ленту заново.");
        return;
      }
      if (!response.ok) throw new Error("feed");
      const doc = new DOMParser().parseFromString(await response.text(), "text/html");
      const next = doc.querySelector("[data-notification-feed]");
      if (!next || next.dataset.stream !== feed.dataset.stream) throw new Error("feed");
      if (ended) return;
      if (feed.contains(document.activeElement)) {
        queued = true;
        return;
      }
      feed.replaceWith(next);
      feed = next;
      if (source.readyState === EventSource.OPEN) setStatus("Обновляется автоматически");
    } catch {
      queued = true;
      if (!ended) {
        setStatus("Не удалось обновить ленту. Повторяем…");
        retry = window.setTimeout(refresh, 3000);
      }
    } finally {
      refreshing = false;
      if (queued && !retry) window.setTimeout(refresh, 0);
    }
  }

  function queueRefresh() {
    queued = true;
    refresh();
  }

  document.addEventListener("focusout", () => window.setTimeout(refresh, 0));
  source.addEventListener("ready", () => {
    setStatus("Обновляется автоматически");
    queueRefresh();
  });
  source.addEventListener("changed", queueRefresh);
  source.addEventListener("expired", () => stop("Сеанс завершён. Откройте ленту заново."));
  source.addEventListener("paused", () => setStatus("Восстанавливаем соединение…"));
  source.onerror = () => {
    if (ended) return;
    if (source.readyState === EventSource.CLOSED) {
      stop("Автообновление остановлено. Обновите страницу для повторного подключения.");
    } else {
      setStatus("Восстанавливаем соединение…");
    }
  };
  window.addEventListener("pagehide", () => source.close(), { once: true });
  window.addEventListener("pageshow", (event) => {
    if (event.persisted) window.location.reload();
  });
})();
