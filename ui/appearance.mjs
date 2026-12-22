// Light, dark or like the system. The Chroma module resolves the approved
// design (chroma/project.mjs) into CSS variables on <html>; style.css uses them.
// Only the mode is the user's choice. It is kept beside the interface's other
// browser data, apart from the settings file, so the command line tool and
// older versions never meet it.
import { mount } from './chroma/chroma.mjs';
import project from './chroma/project.mjs';

const KEY = 'renovo.appearance';
const MODES = ['system', 'light', 'dark'];

function saved() {
  try {
    const choice = JSON.parse(localStorage.getItem(KEY));
    return choice && typeof choice === 'object' ? choice : {};
  } catch {
    return {};
  }
}

// An unknown mode or theme falls back to the start values of the project.
const design = mount(document.documentElement, project, { choice: saved() });

const picker = document.getElementById('set-mode');
picker.value = design.current.mode;
picker.addEventListener('change', () => {
  const mode = picker.value;
  try {
    if (!MODES.includes(mode)) throw new Error(mode);
    localStorage.setItem(KEY, JSON.stringify({ mode }));
  } catch (error) {
    // Not saved, so not taken over either.
    picker.value = design.current.mode;
    window.fail?.(error);
    return;
  }
  design.select({ mode });
});
