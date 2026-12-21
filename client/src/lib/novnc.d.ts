declare module "@novnc/novnc" {
  export default class RFB extends EventTarget {
    constructor(target: HTMLElement, url: string, options: { wsProtocols: string[]; shared: boolean });
    viewOnly: boolean;
    scaleViewport: boolean;
    resizeSession: boolean;
    showDotCursor: boolean;
    background: string;
    focus(): void;
    blur(): void;
    disconnect(): void;
    sendCredentials(credentials: { username?: string; password: string }): void;
  }
}
