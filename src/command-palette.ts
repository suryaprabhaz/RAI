/**
 * Command palette (Ctrl+K / Cmd+K).
 *
 * The palette is a small, dependency-free overlay. It filters a command
 * list with a subsequence fuzzy matcher and supports ArrowUp/ArrowDown,
 * Enter and Escape. Commands are supplied by the host (main.ts) so the
 * palette never reaches into app internals.
 */

export type CommandItem = {
  id: string;
  title: string;
  hint?: string;
  keywords?: string;
  run: () => void | Promise<void>;
};

export function fuzzyScore(query: string, text: string): number {
  const q = query.trim().toLowerCase();
  if (!q) return 1;
  const haystack = text.toLowerCase();
  let score = 0;
  let cursor = 0;
  for (const character of q) {
    const found = haystack.indexOf(character, cursor);
    if (found === -1) return 0;
    score += found === cursor ? 2 : 1;
    cursor = found + 1;
  }
  return score;
}

export function filterCommands(commands: CommandItem[], query: string): CommandItem[] {
  const q = query.trim();
  if (!q) return commands.slice(0, 12);
  const scored = commands
    .map((command) => {
      const text = [command.title, command.hint ?? "", command.keywords ?? ""].join(" ");
      const score = fuzzyScore(q, text);
      return { command, score };
    })
    .filter((entry) => entry.score > 0)
    .sort((a, b) => b.score - a.score || a.command.title.localeCompare(b.command.title));
  return scored.slice(0, 12).map((entry) => entry.command);
}

type PaletteState = {
  backdrop: HTMLDivElement;
  input: HTMLInputElement;
  list: HTMLDivElement;
  empty: HTMLDivElement;
  items: HTMLDivElement[];
  commands: CommandItem[];
  query: string;
  activeIndex: number;
  close: () => void;
};

function renderList(state: PaletteState) {
  const commands = filterCommands(state.commands, state.query);
  state.list.innerHTML = "";
  state.items = [];
  state.empty.hidden = commands.length > 0;
  commands.forEach((command, index) => {
    const item = document.createElement("div");
    item.className = "palette-item" + (index === state.activeIndex ? " is-active" : "");
    item.dataset.id = command.id;
    const title = document.createElement("span");
    title.className = "palette-item-title";
    title.textContent = command.title;
    const hint = document.createElement("span");
    hint.className = "palette-item-hint";
    hint.textContent = command.hint ?? "";
    item.append(title, hint);
    state.list.appendChild(item);
    state.items[index] = item;
  });
  if (state.activeIndex >= state.items.length) {
    state.activeIndex = Math.max(0, state.items.length - 1);
  }
  state.items.forEach((item, index) => item.classList.toggle("is-active", index === state.activeIndex));
}

function setActive(state: PaletteState, index: number) {
  state.activeIndex = index;
  state.items.forEach((item, position) => item.classList.toggle("is-active", position === state.activeIndex));
}

let openPalette: PaletteState | null = null;

export function openCommandPalette(getCommands: () => CommandItem[]): void {
  if (openPalette) return;
  const backdrop = document.createElement("div");
  backdrop.className = "palette-backdrop";
  const box = document.createElement("div");
  box.className = "palette";
  const input = document.createElement("input");
  input.className = "palette-input";
  input.setAttribute("aria-label", "Command palette");
  input.setAttribute("placeholder", "Type a command or search…");
  const list = document.createElement("div");
  list.className = "palette-list";
  const empty = document.createElement("div");
  empty.className = "palette-empty";
  empty.textContent = "No matching commands.";
  empty.hidden = true;
  box.append(input, list, empty);
  backdrop.append(box);
  document.body.appendChild(backdrop);

  const state: PaletteState = {
    backdrop,
    input,
    list,
    empty,
    items: [],
    commands: getCommands(),
    query: "",
    activeIndex: 0,
    close: () => undefined,
  };

  const render = () => {
    state.query = input.value;
    renderList(state);
  };

  input.addEventListener("input", render);
  input.addEventListener("keydown", (event) => {
    if (event.key === "ArrowDown") {
      event.preventDefault();
      setActive(state, (state.activeIndex + 1) % Math.max(1, state.items.length));
    } else if (event.key === "ArrowUp") {
      event.preventDefault();
      setActive(state, (state.activeIndex - 1 + Math.max(1, state.items.length)) % Math.max(1, state.items.length));
    } else if (event.key === "Enter") {
      event.preventDefault();
      const command = state.commands.find((entry) => entry.id === state.items[state.activeIndex]?.dataset.id);
      if (command) {
        closePalette();
        void command.run();
      }
    } else if (event.key === "Escape") {
      event.preventDefault();
      state.close();
    }
  });

  const closePalette = () => {
    if (openPalette === state) openPalette = null;
    document.removeEventListener("keydown", onGlobalKey);
    state.backdrop.remove();
  };
  state.close = closePalette;

  const onGlobalKey = (event: KeyboardEvent) => {
    if ((event.ctrlKey || event.metaKey) && (event.key === "k" || event.key === "K")) {
      event.preventDefault();
      if (openPalette === state) closePalette();
      else openCommandPalette(getCommands);
    }
  };
  document.addEventListener("keydown", onGlobalKey);
  backdrop.addEventListener("click", (event) => {
    if (event.target === backdrop) closePalette();
  });
  list.addEventListener("click", (event) => {
    const item = (event.target as HTMLElement).closest<HTMLDivElement>(".palette-item");
    if (!item) return;
    const command = state.commands.find((entry) => entry.id === item.dataset.id);
    if (command) {
      closePalette();
      void command.run();
    }
  });

  input.focus();
  render();
  openPalette = state;
}

export function closeCommandPalette(): void {
  if (openPalette) {
    openPalette.close();
  }
}
