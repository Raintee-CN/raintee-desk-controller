import type { ManualInput } from "../sharing";

export type Point = { x: number; y: number };

/** Coordinates relative to the visible object-fit: contain image, excluding letterboxing. */
export function imagePoint(
  rect: Pick<DOMRect, "left" | "top" | "width" | "height">,
  imageWidth: number,
  imageHeight: number,
  clientX: number,
  clientY: number,
): Point | null {
  if (!(imageWidth > 0 && imageHeight > 0 && rect.width > 0 && rect.height > 0)) return null;
  const scale = Math.min(rect.width / imageWidth, rect.height / imageHeight);
  const w = imageWidth * scale;
  const h = imageHeight * scale;
  const x = (clientX - rect.left - (rect.width - w) / 2) / w;
  const y = (clientY - rect.top - (rect.height - h) / 2) / h;
  return x >= 0 && x < 1 && y >= 0 && y < 1 ? { x, y } : null;
}

const navigation = new Map([
  ["Enter", "enter"], [" ", "space"], ["Backspace", "backspace"], ["Delete", "delete"],
  ["ArrowUp", "up"], ["ArrowDown", "down"], ["ArrowLeft", "left"], ["ArrowRight", "right"],
  ["Home", "home"], ["End", "end"], ["PageUp", "pageup"], ["PageDown", "pagedown"],
]);

/** Only used on the focused preview. Tab and app shortcuts stay local. */
export function previewKey(event: KeyboardEvent): ManualInput | null {
  if (event.defaultPrevented || event.isComposing || event.repeat || event.metaKey ||
      event.ctrlKey || event.altKey || event.keyCode === 229) return null;
  const key = navigation.get(event.key);
  if (key) return { kind: "key", keys: event.shiftKey ? ["shift", key] : [key] };
  if (Array.from(event.key).length !== 1) return null;
  return { kind: "text", text: event.key };
}
