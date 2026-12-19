/* A revision is acknowledged only after its view has been applied.
   All I/O, DOM feedback and visibility rules are supplied by the host. */
window.createRevisionTracker = ({read, apply, hidden, onError}) => {
  let last = null;
  let invalid = false;
  let running = false;
  let paused = false;

  // Capture before the first data query. A later write must still trigger
  // refresh even if it lands before the initial screen finishes drawing.
  async function baseline() {
    try { last = await read(); }
    catch { invalid = true; }
  }

  async function poll({retry = false} = {}) {
    if (retry) paused = false;
    if (hidden() || running || paused) return false;
    running = true;
    try {
      const next = await read();
      if (invalid || (last !== null && next !== last)) {
        if (!await apply()) return false;
      }
      last = next;
      invalid = false;
      onError(false);
      return true;
    } catch {
      paused = true;
      onError(true);
      return false;
    } finally {
      running = false;
    }
  }

  return {baseline, invalidate: () => { invalid = true; }, poll};
};
