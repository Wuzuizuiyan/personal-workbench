/* 应用内对话框（WebView2 不支持 window.prompt/confirm，全部交互改走这里） */
window.Dialog = (() => {
  /**
   * 表单对话框
   * @param {{title:string, fields:Array<{key,label,value?,placeholder?,type?,options?,required?,hint?,min?,max?,preserveWhitespace?}>, okText?, danger?, message?}} opts
   *        opts.onReady(overlay)：挂载后回调，供调用方做条件显隐/动态校验
   *        opts.onSubmit(values, changes)：可选异步写入，分别传全量与修改项。调用方提示错误并抛出，失败时保留表单。
   * @returns {Promise<Object<string,string>|null>} 确认=各字段值；取消/关闭=null
   */
  function form(opts) {
    return new Promise((resolve) => {
      const origin = document.activeElement;
      const overlay = document.createElement('div');
      overlay.className = 'dlg-overlay';
      const fieldsHtml = opts.fields.map((f) => {
        const control = f.options
          ? `<select class="form-input" data-key="${U.esc(f.key)}" ${f.required ? 'required' : ''}>
               ${f.options.map((o) => `<option value="${U.esc(o.value)}" ${o.value === (f.value ?? '') ? 'selected' : ''}>${U.esc(o.label)}</option>`).join('')}
             </select>`
          : f.type === 'textarea'
          ? `<textarea class="form-input" data-key="${U.esc(f.key)}" rows="${f.rows || 5}"
               placeholder="${U.esc(f.placeholder || '')}" ${f.required ? 'required' : ''}>${U.esc(f.value ?? '')}</textarea>`
          : `<input class="form-input" data-key="${U.esc(f.key)}" type="${f.type || 'text'}"
               value="${U.esc(f.value ?? '')}" placeholder="${U.esc(f.placeholder || '')}"
               ${f.type === 'number' && f.min !== undefined ? `min="${f.min}"` : ''}
               ${f.type === 'number' && f.max !== undefined ? `max="${f.max}"` : ''}
               ${f.required ? 'required' : ''}>`;
        return `<label class="dlg-field">
          <span class="dlg-label">${U.esc(f.label)}</span>
          ${control}
          ${f.hint ? `<span class="dlg-hint">${U.esc(f.hint)}</span>` : ''}
        </label>`;
      }).join('');
      overlay.innerHTML = `
        <div class="dlg-card" role="dialog" aria-modal="true" aria-label="${U.esc(opts.title)}">
          <div class="dlg-title serif">${U.esc(opts.title)}</div>
          ${opts.message ? `<div class="dlg-message">${U.esc(opts.message)}</div>` : ''}
          ${fieldsHtml}
          <div class="dlg-actions">
            <button class="btn" data-act="cancel">取消</button>
            <button class="btn ${opts.danger ? 'danger' : 'primary'}" data-act="ok">${U.esc(opts.okText || '确定')}</button>
          </div>
        </div>`;
      document.body.appendChild(overlay);
      // 挂载后回调（可选）：条件显隐、动态校验等由调用方接管（内置字段结构不变）
      if (typeof opts.onReady === 'function') opts.onReady(overlay);

      // 以控件的实际初值为准，避免换行、颜色和空白规范化被误判为用户修改。
      const preserve = new Set(opts.fields.filter(f=>f.preserveWhitespace).map(f=>f.key));
      const valueOfInput = el => preserve.has(el.dataset.key) ? el.value : el.value.trim();
      const initial = new Map();
      if (opts.onSubmit) {
        overlay.querySelectorAll('[data-key]').forEach(el => initial.set(el.dataset.key, valueOfInput(el)));
      }
      let finished = false, submitting = false;
      const close = (val) => {
        if (finished || submitting) return;
        finished=true;
        overlay.remove();
        document.removeEventListener('keydown',onKey);
        if (origin?.isConnected) origin.focus({preventScroll:true});
        resolve(val);
      };
      const collect = () => {
        const values = {};
        const missing = [];
        overlay.querySelectorAll('[data-key]').forEach((inp) => {
          values[inp.dataset.key] = valueOfInput(inp);
          if (inp.required && !inp.value.trim()) missing.push(inp.dataset.key);
        });
        if (missing.length) {
          // 必填校验失败：toast 提示并保持对话框打开（此前静默返回 null，Enter 无任何反馈）
          const labelOf = Object.fromEntries(opts.fields.map((f) => [f.key, f.label]));
          U.toast(`请填写：${missing.map((k) => labelOf[k] || k).join('、')}`);
          return null;
        }
        return values;
      };
      const onKey = (e) => {
        // 输入法组合态：Escape / Enter（含旧 WebView keyCode 229）一律不关闭、不提交
        if (e.defaultPrevented || U.isImeComposing(e)) return;
        const dialogs=document.querySelectorAll('.dlg-overlay');
        if (dialogs.length && dialogs[dialogs.length-1]!==overlay) return;
        if (e.key==='Escape') { e.preventDefault?.(); close(null); return; }
        if (e.key==='Tab') {
          const controls=[...overlay.querySelectorAll('button, input, select, textarea, a[href]')]
            .filter(el=>!el.disabled && el.getClientRects().length);
          const first=controls[0], last=controls.at(-1);
          if (document.activeElement===(e.shiftKey?first:last) || !controls.includes(document.activeElement)) {
            e.preventDefault(); (e.shiftKey?last:first)?.focus();
          }
          return;
        }
        // 按钮由浏览器处理 Enter，不能把「取消」或下拉选项当成确认。
        if (e.key==='Enter' && !e.repeat && e.target.tagName==='INPUT' && e.target.type!=='checkbox') {
          e.preventDefault();
          overlay.querySelector('[data-act="ok"]').click();
        }
      };
      document.addEventListener('keydown', onKey);
      overlay.addEventListener('mousedown', (e) => { if (e.target === overlay) close(null); });
      const cancel = overlay.querySelector('[data-act="cancel"]');
      const ok = overlay.querySelector('[data-act="ok"]');
      cancel.onclick = () => close(null);
      ok.onclick = async () => {
        if (finished || submitting) return;
        const values = collect();
        if (!values) return;
        if (opts.onSubmit) {
          submitting = true;
          // 只恢复原先启用的控件，保留 onReady 设定的只读条件。
          const enabled = [ok, cancel, ...overlay.querySelectorAll('[data-key]')].filter(el => !el.disabled);
          enabled.forEach(el => { el.disabled = true; });
          overlay.setAttribute('aria-busy', 'true');
          try {
            const changes = Object.fromEntries(
              Object.entries(values).filter(([key, value]) => initial.get(key) !== value)
            );
            await opts.onSubmit(values, changes);
          } catch {
            // api.js 已展示写入错误。保留原节点、字段值和键盘处理，允许修改后重试。
            return;
          } finally {
            submitting = false;
            enabled.forEach(el => { el.disabled = false; });
            overlay.setAttribute('aria-busy', 'false');
          }
        }
        close(values);
      };
      const first = overlay.querySelector('input[data-key], textarea[data-key], select[data-key]') ||
        overlay.querySelector('[data-act="cancel"]');
      first?.focus?.();
      if (first?.tagName==='INPUT' && ['text','password','url'].includes(first.type)) first.select();
    });
  }

  /** 确认对话框 → Promise<boolean> */
  async function confirm(opts) {
    const v = await form({ ...opts, fields: [] });
    return v !== null;
  }

  /** 单字段输入（prompt 的替代品）→ Promise<string|null> */
  async function prompt(title, label, value = '', opts = {}) {
    const v = await form({
      title,
      okText: opts.okText,
      danger: opts.danger,
      fields: [{ key: 'value', label, value, placeholder: opts.placeholder, type: opts.type, hint: opts.hint, min: opts.min, max: opts.max, required: opts.required }],
    });
    return v === null ? null : v.value;
  }

  return { form, confirm, prompt };
})();
