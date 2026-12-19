import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';
import {test} from 'node:test';
import vm from 'node:vm';

const window = {};
vm.runInNewContext(readFileSync(new URL('../src-ui/js/revision.js', import.meta.url),'utf8'), {window});

function mock() {
  const state = {rev:1, reads:0, applies:0, errors:[], hidden:false, fail:false, applied:true};
  const tracker = window.createRevisionTracker({
    async read() {
      state.reads++;
      if (state.fail) throw new Error('not ready');
      return state.rev;
    },
    async apply() { state.applies++; return state.applied; },
    hidden: () => state.hidden,
    onError: failed => state.errors.push(failed),
  });
  return {tracker, state};
}

test('初始读取早于首屏，初次渲染失败和基线失败都会补刷', async () => {
  for (const mode of ['changed','render','baseline']) {
    const {tracker, state} = mock();
    state.fail = mode === 'baseline';
    await tracker.baseline();
    state.fail = false;
    if (mode === 'changed') state.rev++;
    if (mode === 'render') tracker.invalidate();
    await tracker.poll();
    await tracker.poll();
    assert.equal(state.applies,1,mode);
  }
});

test('视图忙或数据没有更新成功时保留待刷新版本', async () => {
  const {tracker, state} = mock();
  await tracker.poll();
  state.rev++;
  state.applied = false;
  assert.equal(await tracker.poll(),false);
  state.applied = true;
  assert.equal(await tracker.poll(),true);
  await tracker.poll();
  assert.equal(state.applies,2);
});

test('隐藏和读取失败不空转，显式重试后恢复', async () => {
  const {tracker, state} = mock();
  await tracker.baseline();
  state.hidden = true;
  await tracker.poll();
  assert.equal(state.reads,1);
  state.hidden = false;
  state.rev = 3;
  state.fail = true;
  await tracker.poll();
  await tracker.poll();
  assert.equal(state.reads,2);
  state.fail = false;
  await tracker.poll({retry:true});
  assert.deepEqual(state.errors,[true,false]);
  assert.equal(state.applies,1);
});

test('刷新期间的新写入在下一轮读取，重入不会重复刷新', async () => {
  const {tracker, state} = mock();
  await tracker.baseline();
  state.rev++;
  let finish;
  state.applied = new Promise(resolve => {finish = resolve;});
  const first = tracker.poll();
  await Promise.resolve();
  state.rev++;
  assert.equal(await tracker.poll(),false);
  finish(true);
  assert.equal(await first,true);
  await tracker.poll();
  assert.equal(state.applies,2);
});
