/* 目录发布只接受最后一次请求。批量刷新中任一读取失败或过期，两个目录都保留旧值。 */
window.createCatalog = function createCatalog(api) {
  // Tauri 返回的数据是 JSON。先复制再冻结，避免修改调用方持有的缓存或测试对象。
  function snapshot(value) {
    if (Array.isArray(value)) return Object.freeze(value.map(snapshot));
    if (!value || typeof value !== 'object') return value;
    return Object.freeze(Object.fromEntries(Object.entries(value).map(([key, item]) => [key, snapshot(item)])));
  }

  let boards = Object.freeze([]), projects = Object.freeze([]), plugins = Object.freeze([]);
  let boardTicket = 0, projectTicket = 0, pluginTicket = 0;
  const data = Object.freeze({
    get boards() { return boards; },
    get projects() { return projects; },
    get plugins() { return plugins; },
  });

  async function refresh(what = 'all', accept = () => true) {
    const readBoards = what !== 'projects', readProjects = what !== 'boards';
    const b = readBoards && ++boardTicket, p = readProjects && ++projectTicket;
    const current = () => accept() && (!readBoards || b === boardTicket) && (!readProjects || p === projectTicket);
    try {
      const [newBoards, newProjects] = await Promise.all([
        readBoards && api.listBoards(true), readProjects && api.listProjects(true),
      ]);
      if (!current()) return false;
      const nextBoards = readBoards ? snapshot(newBoards) : boards;
      const nextProjects = readProjects ? snapshot(newProjects) : projects;
      boards = nextBoards;
      projects = nextProjects;
      return true;
    } catch (error) {
      if (current()) throw error;
      return false;
    }
  }

  async function loadPlugins(accept = () => true) {
    const ticket = ++pluginTicket;
    const current = () => ticket === pluginTicket && accept();
    try {
      const list = await api.listPlugins();
      if (!current()) return null;
      plugins = snapshot(list.filter(p => !p.error));
      return list.filter(p => p.error);
    } catch (error) {
      if (!current()) return null;
      throw error;
    }
  }

  return Object.freeze({ data, refresh, loadPlugins });
};
