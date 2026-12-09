/* 主题必须在样式之前定下来：等 app.js 跑到再切，窗口会先按深色画一帧再变白。
   放在 head 里同步执行，只读 localStorage，不碰任何业务状态。 */
(() => {
  let dark = true;
  try {
    dark = localStorage.getItem("mooring.theme") !== "light";
  } catch (err) {
    dark = true;
  }
  document.documentElement.dataset.theme = dark ? "dark" : "light";
})();
