"use strict";(()=>{var Ot={Backquote:"`",Backslash:"\\",BracketLeft:"[",BracketRight:"]",Comma:",",Digit0:"0",Digit1:"1",Digit2:"2",Digizerux:"3",Digit4:"4",Digit5:"5",Digit6:"6",Digit7:"7",Digit8:"8",Digit9:"9",Equal:"=",Minus:"-",Period:".",Quote:"'",Semicolon:";",Slash:"/"},On=new Map([["\xE5","a"],["\xB4","e"],["\u02C6","i"],["\u02DC","n"],["\xA8","u"],["\u222B","b"],["\xE7","c"],["\u2202","d"],["\u0192","f"],["\xA9","g"],["\u02D9","h"],["\u2206","j"],["\u02DA","k"],["\xAC","l"],["\xB5","m"],["\xF8","o"],["\u03C0","p"],["\u0153","q"],["\xAE","r"],["\xDF","s"],["\u2020","t"],["\u221A","v"],["\u2211","w"],["\u2248","x"],["\xA5","y"],["\u03A9","z"],["\xC5","a"],["\u0131","b"],["\xC7","c"],["\xCE","d"],["\xCF","f"],["\u02DD","g"],["\xD3","h"],["\xD4","j"],["\uF8FF","k"],["\xD2","l"],["\xC2","m"],["\xD8","o"],["\u220F","p"],["\u0152","q"],["\u2030","r"],["\xCD","s"],["\u02C7","t"],["\u25CA","v"],["\u201E","w"],["\u02DB","x"],["\xC1","y"],["\xB8","z"]]);function Dn(e){return/mac|iphone|ipad|ipod/i.test(e)}function We(e){let t=e.toLowerCase();return t==="esc"?"escape":t}function Ht(e,t){let o=We(e.key);if(/^[a-z]$/.test(o))return o;let a=e.code?t?.get(e.code)?.toLowerCase():void 0;if(a&&/^[a-z]$/.test(a))return a;let l=e.altKey?On.get(e.key):void 0;if(l&&e.code===`Key${l.toUpperCase()}`)return l;if(o==="+"&&!e.shiftKey&&!e.altKey&&!e.code?.startsWith("Digit"))return o;let s=e.key==="Unidentified"?e.code?.match(/^Numpad([0-9])$/)?.[1]:void 0;return s||((e.code?Ot[e.code]:void 0)??o)}var $n=new Map(Object.entries(Ot).map(([e,t])=>[t,e]));function zn(e,t){let o=We(e.key),a=$n.get(o);if(!(!a||t?.get(a)?.toLowerCase()!==o))return e.code?.match(/^Key([A-Z])$/)?.[1]?.toLowerCase()}function Fn(e){if(!(!e.shiftKey||e.altKey))return e.key==="{"?"[":e.key==="}"?"]":void 0}function Bn(e){if(!(!e.ctrlKey||!e.shiftKey||e.altKey||e.metaKey)){if(e.code==="Comma"&&e.key===".")return",";if(e.code?.startsWith("Key"))return e.key==="<"?",":e.key===">"?".":void 0}}function qe(e,t,o=!1){let a=Bn(e);if(a)return new Set(e.key==="."?[a]:[a,e.key]);let l=We(e.key),d=new Set([l]);o&&l==="i\u0307"&&d.add("i");let s=Fn(e);s&&d.add(s);let k=e.key.length===1||e.key==="Dead"?e.code?.match(/^Key([A-Z])$/)?.[1]:void 0,A=Ht(e,t);return k&&!/^[a-z]$/.test(A)&&d.add(k.toLowerCase()),d.add(A),d.add(Ht(e)),d}function Un(e,t,o,a=!0){let l=Dn(t),d=zn(e,o),s=!l&&e.getModifierState?.("AltGraph")&&(!e.ctrlKey&&!e.altKey||!/^[a-z0-9]$/i.test(e.key))?new Set:d?new Set([d]):qe(e,l&&e.altKey?o:void 0,a);return{keys:s,matches:h=>s.has(h.key)&&e.metaKey===(h.metaKey||h.modKey&&l)&&e.ctrlKey===(h.ctrlKey||h.modKey&&!l)&&e.shiftKey===h.shiftKey&&e.altKey===h.altKey}}function Dt(e,t,o,a,l=!0){return Un(e,o,a,l).matches(t)}var Le=new Map,$t=(e,...t)=>window.webkit.messageHandlers.zerux.postMessage(JSON.stringify({channel:e,args:t})),g={on(e,t){let o=Le.get(e)??new Set;Le.set(e,o.add(t))},off(e,t){Le.get(e)?.delete(t)},send:$t,sendToHost:$t};window.__zeruxReceive=(e,...t)=>{for(let o of[...Le.get(e)??[]])o(null,...t)};function zt(){let e=Array.from(crypto.getRandomValues(new Uint32Array(2)),o=>o.toString(36)).join(""),t=0;return o=>(t+=1,`${o}_${e}_${t.toString(36)}`)}function Ft(e,t){return!e.isTrusted||e.key!=="Enter"||e.shiftKey||e.isComposing?null:e.metaKey||e.ctrlKey?t?"send":null:"attach"}function Bt(e){return{points:[e],minX:e.x,minY:e.y,maxX:e.x,maxY:e.y,openPath:`M ${e.x} ${e.y}`,openSegments:0}}function Ut(e,t){let o=e.points[e.points.length-1],a=null;if(e.points.length>1){let l=(o.x+t.x)/2,d=(o.y+t.y)/2;e.openPath+=` Q ${o.x} ${o.y} ${l} ${d}`,e.openSegments+=1,e.openSegments===100&&(a=e.openPath,e.openPath=`M ${l} ${d}`,e.openSegments=0)}return e.points.push(t),e.minX=Math.min(e.minX,t.x),e.minY=Math.min(e.minY,t.y),e.maxX=Math.max(e.maxX,t.x),e.maxY=Math.max(e.maxY,t.y),a}function Yt(e){let t=e.points[e.points.length-1];return`${e.openPath} L ${t.x} ${t.y}`}function Xt(e,t){let o=t+3,a=e.minX-o,l=e.minY-o,d=e.maxX+o,s=e.maxY+o;return{x:a,y:l,width:d-a,height:s-l}}var Gt=`/*! tailwindcss v4.3.3 | MIT License | https://tailwindcss.com */
@layer properties;
:root, :host {
  --spacing: 0.25rem;
  --text-xs: 0.75rem;
  --text-xs--line-height: calc(1 / 0.75);
  --text-sm: 0.875rem;
  --text-sm--line-height: calc(1.25 / 0.875);
  --text-lg: 1.125rem;
  --text-lg--line-height: calc(1.75 / 1.125);
  --font-weight-medium: 500;
  --font-weight-semibold: 600;
  --font-weight-bold: 700;
  --blur-xl: 24px;
  --default-font-family: var(--zerux-font-sans);
  --default-mono-font-family: var(--zerux-font-mono);
}
*, ::after, ::before, ::backdrop, ::file-selector-button {
  box-sizing: border-box;
  margin: 0;
  padding: 0;
  border: 0 solid;
}
html, :host {
  line-height: 1.5;
  -webkit-text-size-adjust: 100%;
  tab-size: 4;
  font-family: var(--default-font-family, -apple-system, BlinkMacSystemFont, 'Segoe UI', Roboto, 'Helvetica Neue', 'Noto Sans', Arial, sans-serif, 'Apple Color Emoji', 'Segoe UI Emoji', 'Segoe UI Symbol', 'Noto Color Emoji');
  font-feature-settings: var(--default-font-feature-settings, normal);
  font-variation-settings: var(--default-font-variation-settings, normal);
  -webkit-tap-highlight-color: transparent;
}
hr {
  height: 0;
  color: inherit;
  border-top-width: 1px;
}
abbr:where([title]) {
  -webkit-text-decoration: underline dotted;
  text-decoration: underline dotted;
}
h1, h2, h3, h4, h5, h6 {
  font-size: inherit;
  font-weight: inherit;
}
a {
  color: inherit;
  -webkit-text-decoration: inherit;
  text-decoration: inherit;
}
b, strong {
  font-weight: bolder;
}
code, kbd, samp, pre {
  font-family: var(--default-mono-font-family, ui-monospace, SFMono-Regular, Menlo, Monaco, Consolas, 'Liberation Mono', 'Courier New', monospace);
  font-feature-settings: var(--default-mono-font-feature-settings, normal);
  font-variation-settings: var(--default-mono-font-variation-settings, normal);
  font-size: 1em;
}
small {
  font-size: 80%;
}
sub, sup {
  font-size: 75%;
  line-height: 0;
  position: relative;
  vertical-align: baseline;
}
sub {
  bottom: -0.25em;
}
sup {
  top: -0.5em;
}
table {
  text-indent: 0;
  border-color: inherit;
  border-collapse: collapse;
}
:-moz-focusring:where(:not(iframe)) {
  outline: auto;
}
progress {
  vertical-align: baseline;
}
summary {
  display: list-item;
}
ol, ul, menu {
  list-style: none;
}
img, svg, video, canvas, audio, iframe, embed, object {
  display: block;
  vertical-align: middle;
}
img, video {
  max-width: 100%;
  height: auto;
}
button, input, select, optgroup, textarea, ::file-selector-button {
  font: inherit;
  font-feature-settings: inherit;
  font-variation-settings: inherit;
  letter-spacing: inherit;
  color: inherit;
  border-radius: 0;
  background-color: transparent;
  opacity: 1;
}
:where(select:is([multiple], [size])) optgroup {
  font-weight: bolder;
}
:where(select:is([multiple], [size])) optgroup option {
  padding-inline-start: 20px;
}
::file-selector-button {
  margin-inline-end: 4px;
}
::placeholder {
  opacity: 1;
}
@supports (not (-webkit-appearance: -apple-pay-button))  or (contain-intrinsic-size: 1px) {
  ::placeholder {
    color: currentcolor;
    @supports (color: color-mix(in lab, red, red)) {
      color: color-mix(in oklab, currentcolor 50%, transparent);
    }
  }
}
textarea {
  resize: vertical;
}
::-webkit-search-decoration {
  -webkit-appearance: none;
}
::-webkit-date-and-time-value {
  min-height: 1lh;
  text-align: inherit;
}
::-webkit-datetime-edit {
  display: inline-flex;
}
::-webkit-datetime-edit-fields-wrapper {
  padding: 0;
}
::-webkit-datetime-edit, ::-webkit-datetime-edit-year-field, ::-webkit-datetime-edit-month-field, ::-webkit-datetime-edit-day-field, ::-webkit-datetime-edit-hour-field, ::-webkit-datetime-edit-minute-field, ::-webkit-datetime-edit-second-field, ::-webkit-datetime-edit-millisecond-field, ::-webkit-datetime-edit-meridiem-field {
  padding-block: 0;
}
::-webkit-calendar-picker-indicator {
  line-height: 1;
}
:-moz-ui-invalid {
  box-shadow: none;
}
button, input:where([type='button'], [type='reset'], [type='submit']), ::file-selector-button {
  appearance: button;
}
::-webkit-inner-spin-button, ::-webkit-outer-spin-button {
  height: auto;
}
[hidden]:where(:not([hidden='until-found'])) {
  display: none !important;
}
.pointer-events-auto {
  pointer-events: auto;
}
.pointer-events-none {
  pointer-events: none;
}
.visible {
  visibility: visible;
}
.absolute {
  position: absolute;
}
.fixed {
  position: fixed;
}
.relative {
  position: relative;
}
.inset-0 {
  inset: 0px;
}
.inset-x-0 {
  inset-inline: 0px;
}
.top-0 {
  top: 0px;
}
.top-1\\/2 {
  top: calc(1 / 2 * 100%);
}
.top-2\\.5 {
  top: calc(var(--spacing) * 2.5);
}
.right-2 {
  right: calc(var(--spacing) * 2);
}
.left-1\\/2 {
  left: calc(1 / 2 * 100%);
}
.z-1 {
  z-index: 1;
}
.block {
  display: block;
}
.contents {
  display: contents;
}
.flex {
  display: flex;
}
.grid {
  display: grid;
}
.hidden {
  display: none;
}
.inline-flex {
  display: inline-flex;
}
.h-7 {
  height: calc(var(--spacing) * 7);
}
.h-8 {
  height: calc(var(--spacing) * 8);
}
.max-h-24 {
  max-height: calc(var(--spacing) * 24);
}
.max-h-\\[calc\\(100vh-16px\\)\\] {
  max-height: calc(100vh - 16px);
}
.max-h-\\[min\\(176px\\,calc\\(100vh-180px\\)\\)\\] {
  max-height: min(176px, calc(100vh - 180px));
}
.min-h-7 {
  min-height: calc(var(--spacing) * 7);
}
.min-h-8 {
  min-height: calc(var(--spacing) * 8);
}
.w-6 {
  width: calc(var(--spacing) * 6);
}
.w-7 {
  width: calc(var(--spacing) * 7);
}
.w-8 {
  width: calc(var(--spacing) * 8);
}
.w-\\[min\\(360px\\,calc\\(100vw-16px\\)\\)\\] {
  width: min(360px, calc(100vw - 16px));
}
.w-full {
  width: 100%;
}
.max-w-70 {
  max-width: calc(var(--spacing) * 70);
}
.min-w-0 {
  min-width: 0px;
}
.flex-1 {
  flex: 1;
}
.shrink-0 {
  flex-shrink: 0;
}
.-translate-x-1\\/2 {
  --tw-translate-x: calc(calc(1 / 2 * 100%) * -1);
  translate: var(--tw-translate-x) var(--tw-translate-y);
}
.-translate-y-1\\/2 {
  --tw-translate-y: calc(calc(1 / 2 * 100%) * -1);
  translate: var(--tw-translate-x) var(--tw-translate-y);
}
.cursor-grab {
  cursor: grab;
}
.cursor-pointer {
  cursor: pointer;
}
.resize {
  resize: both;
}
.resize-none {
  resize: none;
}
.appearance-none {
  appearance: none;
}
.grid-cols-\\[22px_minmax\\(0\\,1fr\\)\\] {
  grid-template-columns: 22px minmax(0,1fr);
}
.grid-cols-\\[82px_minmax\\(0\\,1fr\\)\\] {
  grid-template-columns: 82px minmax(0,1fr);
}
.flex-col {
  flex-direction: column;
}
.items-center {
  align-items: center;
}
.items-start {
  align-items: flex-start;
}
.justify-center {
  justify-content: center;
}
.justify-end {
  justify-content: flex-end;
}
.gap-0\\.5 {
  gap: calc(var(--spacing) * 0.5);
}
.gap-1 {
  gap: var(--spacing);
}
.gap-2 {
  gap: calc(var(--spacing) * 2);
}
.truncate {
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.overflow-auto {
  overflow: auto;
}
.overflow-hidden {
  overflow: hidden;
}
.overflow-y-hidden {
  overflow-y: hidden;
}
.rounded-lg {
  border-radius: var(--zerux-radius);
}
.rounded-md {
  border-radius: calc(var(--zerux-radius) - 2px);
}
.rounded-xl {
  border-radius: calc(var(--zerux-radius) + 4px);
}
.border {
  border-style: var(--tw-border-style);
  border-width: 1px;
}
.border-0 {
  border-style: var(--tw-border-style);
  border-width: 0px;
}
.border-t {
  border-top-style: var(--tw-border-style);
  border-top-width: 1px;
}
.border-b {
  border-bottom-style: var(--tw-border-style);
  border-bottom-width: 1px;
}
.border-border {
  border-color: var(--zerux-border);
}
.border-input {
  border-color: var(--zerux-input);
}
.border-primary {
  border-color: var(--zerux-primary);
}
.border-transparent {
  border-color: transparent;
}
.border-b-transparent {
  border-bottom-color: transparent;
}
.bg-background {
  background-color: var(--zerux-background);
}
.bg-muted {
  background-color: var(--zerux-muted);
}
.bg-muted\\/40 {
  background-color: var(--zerux-muted);
  @supports (color: color-mix(in lab, red, red)) {
    background-color: color-mix(in oklab, var(--zerux-muted) 40%, transparent);
  }
}
.bg-popover\\/95 {
  background-color: var(--zerux-popover);
  @supports (color: color-mix(in lab, red, red)) {
    background-color: color-mix(in oklab, var(--zerux-popover) 95%, transparent);
  }
}
.bg-popover\\/96 {
  background-color: var(--zerux-popover);
  @supports (color: color-mix(in lab, red, red)) {
    background-color: color-mix(in oklab, var(--zerux-popover) 96%, transparent);
  }
}
.bg-primary {
  background-color: var(--zerux-primary);
}
.bg-primary\\/10 {
  background-color: var(--zerux-primary);
  @supports (color: color-mix(in lab, red, red)) {
    background-color: color-mix(in oklab, var(--zerux-primary) 10%, transparent);
  }
}
.bg-transparent {
  background-color: transparent;
}
.p-0 {
  padding: 0px;
}
.p-1 {
  padding: var(--spacing);
}
.p-2 {
  padding: calc(var(--spacing) * 2);
}
.px-0 {
  padding-inline: 0px;
}
.px-1 {
  padding-inline: var(--spacing);
}
.px-2 {
  padding-inline: calc(var(--spacing) * 2);
}
.px-2\\.5 {
  padding-inline: calc(var(--spacing) * 2.5);
}
.px-3 {
  padding-inline: calc(var(--spacing) * 3);
}
.py-1 {
  padding-block: var(--spacing);
}
.py-1\\.5 {
  padding-block: calc(var(--spacing) * 1.5);
}
.py-2 {
  padding-block: calc(var(--spacing) * 2);
}
.pb-2 {
  padding-bottom: calc(var(--spacing) * 2);
}
.text-right {
  text-align: right;
}
.font-mono {
  font-family: var(--zerux-font-mono);
}
.font-sans {
  font-family: var(--zerux-font-sans);
}
.text-lg {
  font-size: var(--text-lg);
  line-height: var(--tw-leading, var(--text-lg--line-height));
}
.text-sm {
  font-size: var(--text-sm);
  line-height: var(--tw-leading, var(--text-sm--line-height));
}
.text-xs {
  font-size: var(--text-xs);
  line-height: var(--tw-leading, var(--text-xs--line-height));
}
.leading-5 {
  --tw-leading: calc(var(--spacing) * 5);
  line-height: calc(var(--spacing) * 5);
}
.font-bold {
  --tw-font-weight: var(--font-weight-bold);
  font-weight: var(--font-weight-bold);
}
.font-medium {
  --tw-font-weight: var(--font-weight-medium);
  font-weight: var(--font-weight-medium);
}
.font-semibold {
  --tw-font-weight: var(--font-weight-semibold);
  font-weight: var(--font-weight-semibold);
}
.text-foreground {
  color: var(--zerux-foreground);
}
.text-muted-foreground {
  color: var(--zerux-muted-foreground);
}
.text-popover-foreground {
  color: var(--zerux-popover-foreground);
}
.text-primary {
  color: var(--zerux-primary);
}
.text-primary-foreground {
  color: var(--zerux-primary-foreground);
}
.shadow-2xl {
  --tw-shadow: 0 25px 50px -12px var(--tw-shadow-color, rgb(0 0 0 / 0.25));
  box-shadow: var(--tw-inset-shadow), var(--tw-inset-ring-shadow), var(--tw-ring-offset-shadow), var(--tw-ring-shadow), var(--tw-shadow);
}
.shadow-lg {
  --tw-shadow: 0 10px 15px -3px var(--tw-shadow-color, rgb(0 0 0 / 0.1)), 0 4px 6px -4px var(--tw-shadow-color, rgb(0 0 0 / 0.1));
  box-shadow: var(--tw-inset-shadow), var(--tw-inset-ring-shadow), var(--tw-ring-offset-shadow), var(--tw-ring-shadow), var(--tw-shadow);
}
.shadow-md {
  --tw-shadow: 0 4px 6px -1px var(--tw-shadow-color, rgb(0 0 0 / 0.1)), 0 2px 4px -2px var(--tw-shadow-color, rgb(0 0 0 / 0.1));
  box-shadow: var(--tw-inset-shadow), var(--tw-inset-ring-shadow), var(--tw-ring-offset-shadow), var(--tw-ring-shadow), var(--tw-shadow);
}
.shadow-sm {
  --tw-shadow: 0 1px 3px 0 var(--tw-shadow-color, rgb(0 0 0 / 0.1)), 0 1px 2px -1px var(--tw-shadow-color, rgb(0 0 0 / 0.1));
  box-shadow: var(--tw-inset-shadow), var(--tw-inset-ring-shadow), var(--tw-ring-offset-shadow), var(--tw-ring-shadow), var(--tw-shadow);
}
.shadow-xs {
  --tw-shadow: 0 1px 2px 0 var(--tw-shadow-color, rgb(0 0 0 / 0.05));
  box-shadow: var(--tw-inset-shadow), var(--tw-inset-ring-shadow), var(--tw-ring-offset-shadow), var(--tw-ring-shadow), var(--tw-shadow);
}
.ring-0 {
  --tw-ring-shadow: var(--tw-ring-inset,) 0 0 0 calc(0px + var(--tw-ring-offset-width)) var(--tw-ring-color, currentcolor);
  box-shadow: var(--tw-inset-shadow), var(--tw-inset-ring-shadow), var(--tw-ring-offset-shadow), var(--tw-ring-shadow), var(--tw-shadow);
}
.blur {
  --tw-blur: blur(8px);
  filter: var(--tw-blur,) var(--tw-brightness,) var(--tw-contrast,) var(--tw-grayscale,) var(--tw-hue-rotate,) var(--tw-invert,) var(--tw-saturate,) var(--tw-sepia,) var(--tw-drop-shadow,);
}
.backdrop-blur-xl {
  --tw-backdrop-blur: blur(var(--blur-xl));
  -webkit-backdrop-filter: var(--tw-backdrop-blur,) var(--tw-backdrop-brightness,) var(--tw-backdrop-contrast,) var(--tw-backdrop-grayscale,) var(--tw-backdrop-hue-rotate,) var(--tw-backdrop-invert,) var(--tw-backdrop-opacity,) var(--tw-backdrop-saturate,) var(--tw-backdrop-sepia,);
  backdrop-filter: var(--tw-backdrop-blur,) var(--tw-backdrop-brightness,) var(--tw-backdrop-contrast,) var(--tw-backdrop-grayscale,) var(--tw-backdrop-hue-rotate,) var(--tw-backdrop-invert,) var(--tw-backdrop-opacity,) var(--tw-backdrop-saturate,) var(--tw-backdrop-sepia,);
}
.outline-none {
  --tw-outline-style: none;
  outline-style: none;
}
.select-none {
  -webkit-user-select: none;
  user-select: none;
}
.placeholder\\:text-muted-foreground::placeholder {
  color: var(--zerux-muted-foreground);
}
@media (hover: hover) {
  .hover\\:bg-accent:hover {
    background-color: var(--zerux-accent);
  }
  .hover\\:bg-primary\\/90:hover {
    background-color: var(--zerux-primary);
  }
  @supports (color: color-mix(in lab, red, red)) {
    .hover\\:bg-primary\\/90:hover {
      background-color: color-mix(in oklab, var(--zerux-primary) 90%, transparent);
    }
  }
  .hover\\:text-accent-foreground:hover {
    color: var(--zerux-accent-foreground);
  }
}
.focus\\:border-b-primary:focus {
  border-bottom-color: var(--zerux-primary);
}
.focus\\:ring-0:focus {
  --tw-ring-shadow: var(--tw-ring-inset,) 0 0 0 calc(0px + var(--tw-ring-offset-width)) var(--tw-ring-color, currentcolor);
  box-shadow: var(--tw-inset-shadow), var(--tw-inset-ring-shadow), var(--tw-ring-offset-shadow), var(--tw-ring-shadow), var(--tw-shadow);
}
.focus\\:outline-none:focus {
  --tw-outline-style: none;
  outline-style: none;
}
.disabled\\:pointer-events-none:disabled {
  pointer-events: none;
}
.disabled\\:opacity-60:disabled {
  opacity: 60%;
}
:host {
  --zerux-font-sans: "DM Sans Variable", "DM Sans", -apple-system, BlinkMacSystemFont, "Segoe UI", system-ui,
    sans-serif;
  --zerux-font-mono: "SF Mono", "SFMono-Regular", "JetBrains Mono", Consolas, "Liberation Mono", Menlo, monospace;
  --zerux-radius: 0.625rem;
  --zerux-background: white;
  --zerux-foreground: oklch(0.269 0 0);
  --zerux-popover: white;
  --zerux-popover-foreground: oklch(0.269 0 0);
  --zerux-primary: oklch(0.488 0.217 264);
  --zerux-primary-foreground: white;
  --zerux-destructive: oklch(0.577 0.245 27.325);
  --zerux-muted: rgb(0 0 0 / 4%);
  --zerux-muted-foreground: oklch(0.556 0 0);
  --zerux-accent: rgb(0 0 0 / 4%);
  --zerux-accent-foreground: oklch(0.269 0 0);
  --zerux-border: rgb(0 0 0 / 8%);
  --zerux-input: rgb(0 0 0 / 10%);
  --zerux-ring: oklch(0.488 0.217 264);
  color: var(--zerux-foreground);
  font-family: var(--zerux-font-sans);
}
* {
  box-sizing: border-box;
  border-color: var(--zerux-border);
}
button, input, select, textarea {
  font: inherit;
}
button:focus-visible, input:focus-visible, select:focus-visible, textarea:focus-visible {
  outline: 2px solid var(--zerux-ring);
  @supports (color: color-mix(in lab, red, red)) {
    outline: 2px solid color-mix(in srgb, var(--zerux-ring) 72%, transparent);
  }
  outline-offset: -2px;
}
[hidden] {
  display: none !important;
}
@property --tw-translate-x {
  syntax: "*";
  inherits: false;
  initial-value: 0;
}
@property --tw-translate-y {
  syntax: "*";
  inherits: false;
  initial-value: 0;
}
@property --tw-translate-z {
  syntax: "*";
  inherits: false;
  initial-value: 0;
}
@property --tw-border-style {
  syntax: "*";
  inherits: false;
  initial-value: solid;
}
@property --tw-leading {
  syntax: "*";
  inherits: false;
}
@property --tw-font-weight {
  syntax: "*";
  inherits: false;
}
@property --tw-shadow {
  syntax: "*";
  inherits: false;
  initial-value: 0 0 #0000;
}
@property --tw-shadow-color {
  syntax: "*";
  inherits: false;
}
@property --tw-shadow-alpha {
  syntax: "<percentage>";
  inherits: false;
  initial-value: 100%;
}
@property --tw-inset-shadow {
  syntax: "*";
  inherits: false;
  initial-value: 0 0 #0000;
}
@property --tw-inset-shadow-color {
  syntax: "*";
  inherits: false;
}
@property --tw-inset-shadow-alpha {
  syntax: "<percentage>";
  inherits: false;
  initial-value: 100%;
}
@property --tw-ring-color {
  syntax: "*";
  inherits: false;
}
@property --tw-ring-shadow {
  syntax: "*";
  inherits: false;
  initial-value: 0 0 #0000;
}
@property --tw-inset-ring-color {
  syntax: "*";
  inherits: false;
}
@property --tw-inset-ring-shadow {
  syntax: "*";
  inherits: false;
  initial-value: 0 0 #0000;
}
@property --tw-ring-inset {
  syntax: "*";
  inherits: false;
}
@property --tw-ring-offset-width {
  syntax: "<length>";
  inherits: false;
  initial-value: 0px;
}
@property --tw-ring-offset-color {
  syntax: "*";
  inherits: false;
  initial-value: #fff;
}
@property --tw-ring-offset-shadow {
  syntax: "*";
  inherits: false;
  initial-value: 0 0 #0000;
}
@property --tw-blur {
  syntax: "*";
  inherits: false;
}
@property --tw-brightness {
  syntax: "*";
  inherits: false;
}
@property --tw-contrast {
  syntax: "*";
  inherits: false;
}
@property --tw-grayscale {
  syntax: "*";
  inherits: false;
}
@property --tw-hue-rotate {
  syntax: "*";
  inherits: false;
}
@property --tw-invert {
  syntax: "*";
  inherits: false;
}
@property --tw-opacity {
  syntax: "*";
  inherits: false;
}
@property --tw-saturate {
  syntax: "*";
  inherits: false;
}
@property --tw-sepia {
  syntax: "*";
  inherits: false;
}
@property --tw-drop-shadow {
  syntax: "*";
  inherits: false;
}
@property --tw-drop-shadow-color {
  syntax: "*";
  inherits: false;
}
@property --tw-drop-shadow-alpha {
  syntax: "<percentage>";
  inherits: false;
  initial-value: 100%;
}
@property --tw-drop-shadow-size {
  syntax: "*";
  inherits: false;
}
@property --tw-backdrop-blur {
  syntax: "*";
  inherits: false;
}
@property --tw-backdrop-brightness {
  syntax: "*";
  inherits: false;
}
@property --tw-backdrop-contrast {
  syntax: "*";
  inherits: false;
}
@property --tw-backdrop-grayscale {
  syntax: "*";
  inherits: false;
}
@property --tw-backdrop-hue-rotate {
  syntax: "*";
  inherits: false;
}
@property --tw-backdrop-invert {
  syntax: "*";
  inherits: false;
}
@property --tw-backdrop-opacity {
  syntax: "*";
  inherits: false;
}
@property --tw-backdrop-saturate {
  syntax: "*";
  inherits: false;
}
@property --tw-backdrop-sepia {
  syntax: "*";
  inherits: false;
}
@layer properties {
    *, ::before, ::after, ::backdrop {
      --tw-translate-x: 0;
      --tw-translate-y: 0;
      --tw-translate-z: 0;
      --tw-border-style: solid;
      --tw-leading: initial;
      --tw-font-weight: initial;
      --tw-shadow: 0 0 #0000;
      --tw-shadow-color: initial;
      --tw-shadow-alpha: 100%;
      --tw-inset-shadow: 0 0 #0000;
      --tw-inset-shadow-color: initial;
      --tw-inset-shadow-alpha: 100%;
      --tw-ring-color: initial;
      --tw-ring-shadow: 0 0 #0000;
      --tw-inset-ring-color: initial;
      --tw-inset-ring-shadow: 0 0 #0000;
      --tw-ring-inset: initial;
      --tw-ring-offset-width: 0px;
      --tw-ring-offset-color: #fff;
      --tw-ring-offset-shadow: 0 0 #0000;
      --tw-blur: initial;
      --tw-brightness: initial;
      --tw-contrast: initial;
      --tw-grayscale: initial;
      --tw-hue-rotate: initial;
      --tw-invert: initial;
      --tw-opacity: initial;
      --tw-saturate: initial;
      --tw-sepia: initial;
      --tw-drop-shadow: initial;
      --tw-drop-shadow-color: initial;
      --tw-drop-shadow-alpha: 100%;
      --tw-drop-shadow-size: initial;
      --tw-backdrop-blur: initial;
      --tw-backdrop-brightness: initial;
      --tw-backdrop-contrast: initial;
      --tw-backdrop-grayscale: initial;
      --tw-backdrop-hue-rotate: initial;
      --tw-backdrop-invert: initial;
      --tw-backdrop-opacity: initial;
      --tw-backdrop-saturate: initial;
      --tw-backdrop-sepia: initial;
    }
}
`;var jt="zerux:element-context",Ze="zerux:element-context-reply";var Vt={elementContext:e=>new Promise((t,o)=>{let a=crypto.getRandomValues(new Uint32Array(2)).join("-"),l=d=>{let{detail:s}=d;if(typeof s!="string")return;let[h,k]=JSON.parse(s);h===a&&(document.removeEventListener(Ze,l),k?t(k):o(new Error("The page could not describe this element.")))};document.addEventListener(Ze,l),e.dispatchEvent(new CustomEvent(jt,{bubbles:!0,composed:!0,detail:a}))})};function Qe(e,t,o,a){for(let l of e.elementsFromPoint(t,o)){if(!e.contains(l)||a(l))continue;return(l.shadowRoot&&Qe(l.shadowRoot,t,o,a))??l}return null}var Ce=e=>e.replace(/[.*+?^${}()|[\]\\]/g,"\\$&"),Yn=[{separator:"/",dot:".",origin:e=>e},{separator:"%2F",dot:".",origin:encodeURIComponent},{separator:"\\/",dot:"\\.",origin:e=>e.replace(/[^\w-]/g,"\\$&")}];function ye(e,t){let o=/^https?:(\/\/[^/]+)$/i.exec(t);return Yn.reduce((a,l)=>{let d=Ce(l.separator),s=o?`|${Ce(l.origin(t))}|${Ce(l.origin(o[1]))}`:"",h=new RegExp(`(^|[\\s"'(=,;>#\`]${s})${d}api${d}assets${d}[\\w-]+${Ce(l.dot)}[\\w-]{43}(?=${d}|$)`,"gi");return a.replace(h,`$1${l.separator}api${l.separator}assets`)},e)}var Te={showKeyPresses:!1,showMousePresses:!1};function Wt(e,t){if(["Dead","Process","Unidentified",""].includes(e.key))return null;let o=[e.ctrlKey||e.key==="Control"?t?"\u2303":"Ctrl":null,e.altKey||e.key==="Alt"?t?"\u2325":"Alt":null,e.shiftKey||e.key==="Shift"?t?"\u21E7":"Shift":null,e.metaKey||e.key==="Meta"?t?"\u2318":"Win":null].filter(l=>l!==null),a={Enter:"\u21B5",Tab:"\u21E5",Backspace:"\u232B",Delete:"\u2326",Escape:"Esc",ArrowUp:"\u2191",ArrowDown:"\u2193",ArrowLeft:"\u2190",ArrowRight:"\u2192"," ":"Space",Space:"Space"};return["Control","Alt","Shift","Meta"].includes(e.key)||o.push(a[e.key]??(e.key.length===1?e.key.toUpperCase():e.key)),o.join(t?"":" + ")}function Je(e){let t=e.activeElement;for(;t?.shadowRoot?.activeElement;)t=t.shadowRoot.activeElement;return t?.tagName==="IFRAME"||t?.tagName.includes("-")===!0||t?.getAttribute("type")?.toLowerCase()==="password"}var Xn="http://www.w3.org/2000/svg";function oe(e,[t,o,a=[]]){let l=e.createElementNS(Xn,t);for(let[d,s]of Object.entries(o))l.setAttribute(d,s);for(let d of a)l.appendChild(oe(e,d));return l}var qt="all:initial;margin:0;padding:0;border:0;background:transparent;overflow:visible;inset:auto;animation:none;transition:none;";function Zt(e,t,o=Te,a=()=>{}){let l=e.createElement("style");l.textContent="html, html * { cursor: none !important; } [data-zerux-recording-cursor]::backdrop, [data-zerux-recording-agent-cursor]::backdrop { display: none !important; } @media (prefers-reduced-motion: reduce) { [data-zerux-recording-agent-cursor] { transition: none !important; } }";let d=e.createElement("div");d.setAttribute("aria-hidden","true"),d.setAttribute("data-zerux-recording-cursor",""),d.popover="manual",d.style.cssText=qt+"position:fixed;left:0;top:0;width:16px;height:24px;pointer-events:none;z-index:2147483647;display:none;",d.appendChild(oe(e,["svg",{width:"16",height:"24",viewBox:"0 0 16 24"},[["path",{d:"M1 1v18l4-4 4 8 3-1.5-4-8H15Z",fill:"black",stroke:"white","stroke-width":"1.5","stroke-linejoin":"round"}]]]));let s=e.createElement("div");s.setAttribute("aria-hidden","true"),s.setAttribute("data-zerux-recording-agent-cursor",""),s.popover="manual",s.style.cssText=qt+"position:fixed;left:0;top:0;width:20px;height:20px;pointer-events:none;z-index:2147483647;display:none;filter:drop-shadow(0 1px 2px #0003);transition:transform 150ms ease-out,opacity 150ms ease-out;";let h=oe(e,["svg",{width:"20",height:"20",viewBox:"0 0 24 24",fill:"var(--recording-cursor-background,white)",stroke:"var(--recording-cursor-primary,#2563eb)","stroke-width":"2","stroke-linecap":"round","stroke-linejoin":"round"},[["path",{d:"M4.037 4.688a.495.495 0 0 1 .651-.651l16 6.5a.5.5 0 0 1-.063.947l-6.124 1.58a2 2 0 0 0-1.438 1.435l-1.579 6.126a.5.5 0 0 1-.947.063z"}]]]);h.style.transform="translate(-2px,-2px)",s.appendChild(h),e.documentElement.append(l,d,s);let k=[d,s],A=()=>{for(let u of k)!u.isConnected||typeof u.showPopover!="function"||(u.matches(":popover-open")&&u.hidePopover(),u.showPopover())};A();let I=new MutationObserver(A);I.observe(e,{subtree:!0,attributes:!0,attributeFilter:["open"]});let O=u=>{k.some(m=>m===u.target)||"newState"in u&&u.newState==="open"&&A()};e.addEventListener("toggle",O,!0),e.addEventListener("fullscreenchange",A);let z="none",b=null,G=()=>{b&&(d.style.transform=`translate(${b.x}px, ${b.y}px)`,d.style.display="block")},P=!1,S,v=(u,m)=>{m&&(b=m),z=u,u==="agent"&&(d.style.display="none"),u==="human"&&G(),P||(s.style.opacity=u==="human"?"0.18":"0.35")},F=u=>{s.style.setProperty("--recording-cursor-primary",u?.primary??"#2563eb"),s.style.setProperty("--recording-cursor-background",u?.background??"white")},ce=null,C=null,w=!1,M,K,j=()=>{M!==void 0&&t.cancelAnimationFrame(M),M=void 0,K=void 0},ue=(u,m=!1)=>{if(!o.showKeyPresses)return;let W=Je(e)?null:Wt(u,/Mac/.test(t.navigator.platform));ce=W,C=null,a({type:"key",label:W,held:m,width:t.innerWidth})},ie=(u,m)=>{if(!o.showMousePresses||m==="move"&&!w)return;m==="down"&&(w=!0),m==="up"&&(w=!1);let W={type:"pointer",phase:m,...u,width:t.innerWidth,height:t.innerHeight};m==="move"?(K=W,M??=t.requestAnimationFrame(()=>{M=void 0,K&&a(K),K=void 0})):(j(),a(W))},B=(u,m="move")=>{s.style.transform=`translate(${u.x}px, ${u.y}px)`,s.style.display="block",s.style.opacity="1",P=!0,t.clearTimeout(S),S=t.setTimeout(()=>{P=!1,s.style.opacity=z==="human"?"0.18":"0.35"},700),ie(u,m)},x=u=>{z!=="agent"&&(b=u,G())},T=u=>{if(u.pointerType==="touch")return;let m={x:u.clientX,y:u.clientY};x(m),ie(m,"move")},E=(u,m)=>{m==="down"&&x(u),ie(u,m)},ae=u=>{u.pointerType!=="touch"&&E({x:u.clientX,y:u.clientY},"down")},_=u=>{u.pointerType!=="touch"&&E({x:u.clientX,y:u.clientY},"up")},pe=u=>{u.isComposing||u.repeat||(ue(u,!0),C={code:u.code||u.key,withCommand:u.metaKey&&u.key!=="Meta"})},q=u=>{if(!o.showKeyPresses||C===null)return;let m=C.withCommand&&u.key==="Meta";C.code!==(u.code||u.key)&&!m||(C=null,a({type:"key",label:Je(e)?null:ce,held:!1,width:t.innerWidth}))},H=()=>{C=null,d.style.display="none",w=!1,j(),(o.showKeyPresses||o.showMousePresses)&&a({type:"clear"})},V=u=>{u.relatedTarget===null&&H()};return t.addEventListener("pointermove",T,!0),t.addEventListener("pointerdown",ae,!0),t.addEventListener("pointerup",_,!0),t.addEventListener("pointercancel",_,!0),t.addEventListener("keydown",pe,!0),t.addEventListener("keyup",q,!0),t.addEventListener("pointerout",V,!0),t.addEventListener("blur",H),{move:B,press:E,keyPress:ue,setController:v,setTheme:F,dispose:()=>{t.removeEventListener("pointermove",T,!0),t.removeEventListener("pointerdown",ae,!0),t.removeEventListener("pointerup",_,!0),t.removeEventListener("pointercancel",_,!0),t.removeEventListener("keydown",pe,!0),t.removeEventListener("keyup",q,!0),t.removeEventListener("pointerout",V,!0),t.removeEventListener("blur",H),I.disconnect(),e.removeEventListener("toggle",O,!0),e.removeEventListener("fullscreenchange",A),j(),t.clearTimeout(S),d.remove(),s.remove(),l.remove()}}}var Qt="preview:start-pick",Ne="preview:cancel-pick",et="preview:element-picked",tt="preview:annotation-captured",Jt="preview:annotation-theme",en="preview:annotation-send-enabled",Re="preview:human-input",nt="preview:pointer-down",tn="preview:recording-cursor",nn="preview:recording-pointer",on="preview:recording-key",rn="preview:recording-input",an="preview:recording-controller",sn="preview:thumb-press";var R="data-zerux-annotation-ui",yn="data-zerux-annotation-input",ln=2147483646,we="var(--zerux-primary)",ot="color-mix(in srgb, var(--zerux-primary) 10%, transparent)",Gn=20,jn=5e3,ct=1,dn=10,cn=["pointerdown","focusin","focusout","wheel","touchstart","touchmove"],$=null;g.on(tn,(e,t,o,a)=>{if(t===!0){let l=typeof o=="object"&&o!==null?{showKeyPresses:"showKeyPresses"in o&&o.showKeyPresses===!0,showMousePresses:"showMousePresses"in o&&o.showMousePresses===!0}:Te;$??=Zt(document,window,l,d=>g.send(rn,d)),$.setTheme(ve),(a==="agent"||a==="human"||a==="none")&&$.setController(a)}else $?.dispose(),$=null});g.on(an,(e,t,o)=>{let a=typeof o=="object"&&o!==null&&"x"in o&&typeof o.x=="number"&&Number.isFinite(o.x)&&"y"in o&&typeof o.y=="number"&&Number.isFinite(o.y)?{x:o.x,y:o.y}:void 0;(t==="agent"||t==="human"||t==="none")&&$?.setController(t,a)});g.on(on,(e,t)=>{typeof t!="object"||t===null||!("key"in t)||typeof t.key!="string"||$?.keyPress({key:t.key,metaKey:"metaKey"in t&&t.metaKey===!0,ctrlKey:"ctrlKey"in t&&t.ctrlKey===!0,altKey:"altKey"in t&&t.altKey===!0,shiftKey:"shiftKey"in t&&t.shiftKey===!0})});g.on(nn,(e,t)=>{typeof t=="object"&&t!==null&&"x"in t&&typeof t.x=="number"&&Number.isFinite(t.x)&&"y"in t&&typeof t.y=="number"&&Number.isFinite(t.y)&&$?.move({x:t.x,y:t.y},"phase"in t&&t.phase==="click"?"click":"move")});var Q=null,ve=null,un=(e,t)=>{if(!t)return;e.style.colorScheme=t.colorScheme;let o={"--zerux-radius":t.radius,"--zerux-background":t.background,"--zerux-foreground":t.foreground,"--zerux-popover":t.popover,"--zerux-popover-foreground":t.popoverForeground,"--zerux-primary":t.primary,"--zerux-primary-foreground":t.primaryForeground,"--zerux-muted":t.muted,"--zerux-muted-foreground":t.mutedForeground,"--zerux-accent":t.accent,"--zerux-accent-foreground":t.accentForeground,"--zerux-border":t.border,"--zerux-input":t.input,"--zerux-ring":t.ring,"--zerux-font-sans":t.fontSans,"--zerux-font-mono":t.fontMono};for(let[a,l]of Object.entries(o))e.style.setProperty(a,l)},Vn=e=>{e.isTrusted&&(g.sendToHost(nt),g.send(Re,{kind:"pointer",x:e.clientX,y:e.clientY,button:e.button}))},Wn=e=>{e.isTrusted&&g.send(Re,{kind:"key",key:e.key,code:e.code})};window.addEventListener("pointerdown",Vn,!0);window.addEventListener("keydown",Wn,!0);var qn=e=>{!Q||!(e.target instanceof Element)||!re(e.target)||(Q.handleOverlayKey(e),e.stopImmediatePropagation())};for(let e of["keydown","keypress","keyup"])window.addEventListener(e,qn,!0);var rt=null;g.on(sn,(e,t,o,a,l)=>{if(t!=="down"&&t!=="up"||typeof o!="number"||typeof a!="number"||typeof l!="number")return;let d=document.querySelector("iframe:hover, frame:hover, object:hover, embed:hover");if(t==="up"){let s=rt;rt=null,s&&$?.press(d?s:{x:o,y:a},"up");return}d||(rt={x:o,y:a},g.sendToHost(nt),g.send(Re,{kind:"pointer",x:o,y:a,button:l}),$?.press({x:o,y:a},"down"))});var Me=zt(),at=e=>({x:e.left,y:e.top,width:e.width,height:e.height}),pn=(e,t,o,a)=>({x:Math.min(e,o),y:Math.min(t,a),width:Math.abs(o-e),height:Math.abs(a-t)}),Zn=e=>e.width>=3&&e.height>=3;function mn(e,t=20){if(e.length===0)return null;let o=Math.min(...e.map(s=>s.x)),a=Math.min(...e.map(s=>s.y)),l=Math.max(...e.map(s=>s.x+s.width)),d=Math.max(...e.map(s=>s.y+s.height));return{x:o-t,y:a-t,width:l-o+t*2,height:d-a+t*2}}function re(e){return e instanceof Element&&e.closest(`[${R}]`)!==null}function hn(e,t){return Qe(document,e,t,o=>re(o)||o.hasAttribute(yn)||o===document.documentElement||o===document.body)}function Qn(e){let t=e.tagName.toLowerCase(),o=e.id?`#${e.id}`:"",a=e instanceof HTMLElement&&typeof e.className=="string"?e.className.trim().split(/\s+/).filter(Boolean).slice(0,2).map(l=>`.${l}`).join(""):"";return`${t}${o}${a}`}function Ke(e,t){let o=document.createElement("div");return o.setAttribute(R,""),o.style.cssText=["position:fixed","pointer-events:none",`border:2px solid ${e}`,`background:${t}`,"border-radius:3px","box-sizing:border-box","display:none",`z-index:${ct}`].join(";"),o}function Oe(e,t){if(t.width<=0||t.height<=0){e.style.display="none";return}e.style.display="block",e.style.transform=`translate(${t.x}px, ${t.y}px)`,e.style.width=`${t.width}px`,e.style.height=`${t.height}px`}var fn=e=>e.matches(":popover-open, :modal, :fullscreen");function st(e){let t=e.getBoundingClientRect(),o=Math.max(0,t.left),a=Math.max(0,t.top),l=Math.min(document.documentElement.clientWidth,t.right),d=Math.min(document.documentElement.clientHeight,t.bottom);if(getComputedStyle(e).position!=="fixed"&&!fn(e))for(let s=e.parentElement;s&&!(s===document.body||s===document.documentElement);s=s.parentElement){let h=getComputedStyle(s);if(h.display!=="contents"){let k=s.getBoundingClientRect(),A=k.left+s.clientLeft,I=k.top+s.clientTop;h.overflowX!=="visible"&&(o=Math.max(o,A),l=Math.min(l,A+s.clientWidth)),h.overflowY!=="visible"&&(a=Math.max(a,I),d=Math.min(d,I+s.clientHeight))}if(fn(s))break}return{x:o,y:a,width:Math.max(0,l-o),height:Math.max(0,d-a)}}function Jn(){let e=document.createElement("div");return e.setAttribute(R,""),e.className="fixed z-1 max-w-70 overflow-hidden rounded-md bg-primary px-2 py-1 font-sans text-xs font-semibold text-primary-foreground shadow-md",e.style.cssText=["position:fixed","pointer-events:none","white-space:nowrap","text-overflow:ellipsis",`z-index:${ct}`].join(";"),e}function it(e){if(!e.element.isConnected){e.outline.style.display="none",e.label.style.display="none";return}e.rect=at(e.element.getBoundingClientRect());let t=st(e.element);if(Oe(e.outline,t),t.width===0||t.height===0){e.label.style.display="none";return}e.label.textContent=Qn(e.element),e.label.style.display="block",e.label.style.transform=`translate(${Math.max(4,t.x)}px, ${Math.max(4,t.y-22)}px)`}var ut=(e,t)=>typeof e=="object"&&e!==null?Reflect.get(e,t):void 0,pt=(e,t)=>{let o=ut(e,t);return typeof o=="string"?o:null},De=(e,t)=>{let o=pt(e,t);return o===null?null:ye(o,location.origin)},gn=(e,t)=>{let o=ut(e,t);return typeof o=="number"&&Number.isFinite(o)?o:null},eo=e=>({functionName:pt(e,"functionName"),fileName:De(e,"fileName"),lineNumber:gn(e,"lineNumber"),columnNumber:gn(e,"columnNumber")});function to(e,t){let o;return Promise.race([e,new Promise(a=>{o=setTimeout(()=>a(null),t)})]).finally(()=>clearTimeout(o))}var _e=500;async function no(e){let t={pageUrl:ye(location.href,location.origin),pageTitle:document.title?.trim()||null,tagName:e.tagName.toLowerCase(),pickedAt:new Date().toISOString()};try{let s=await to(Promise.resolve(Vt.elementContext(e)),jn);if(typeof s=="object"&&s!==null){let h=ut(s,"stack"),k=Array.isArray(h)?h.map(eo):[];return{...t,selector:De(s,"selector"),htmlPreview:De(s,"htmlPreview")??"",componentName:pt(s,"componentName"),source:k[0]??null,stack:k,styles:De(s,"styles")??""}}}catch{}let o=ye(e.outerHTML,location.origin),a=o.charCodeAt(_e-1),l=o.charCodeAt(_e),d=a>=55296&&a<=56319&&l>=56320&&l<=57343;return{...t,selector:null,htmlPreview:o.slice(0,d?_e-1:_e),componentName:null,source:null,stack:[],styles:""}}function Ie(e,t){let o=document.createElement("button");return o.type="button",o.textContent=e,o.title=t,o.className="inline-flex h-7 cursor-pointer items-center justify-center rounded-md border border-transparent px-2 font-sans text-xs font-medium text-foreground outline-none hover:bg-accent disabled:pointer-events-none disabled:opacity-60",o}function lt(e){e.setAttribute("aria-label",e.getAttribute("aria-label")??"Style value"),e.className="h-7 min-w-0 w-full appearance-none rounded-md border border-input bg-background px-2 font-mono text-xs text-foreground shadow-xs outline-none"}function dt(e){let t=document.createElement("div");t.style.cssText="position:relative;min-width:0";let o=document.createElement("span");return o.textContent=e.dataset.unit??"",o.className="pointer-events-none absolute top-1/2 right-2 -translate-y-1/2 font-mono text-xs text-muted-foreground",t.append(e,o),t}function Z(e,t){let o=document.createElement("label");o.className="grid min-h-7 grid-cols-[82px_minmax(0,1fr)] items-center gap-2 font-sans text-xs font-medium text-muted-foreground";let a=document.createElement("span");return a.textContent=e,lt(t),o.append(a,t instanceof HTMLInputElement&&t.dataset.unit?dt(t):t),o}function He(){let e=document.createElement("section");return e.className="grid gap-1 border-t border-border py-2",e}function be(e,t="0"){let o=document.createElement("input");return o.type="number",o.placeholder=t,o.style.paddingRight="30px",o.dataset.unit=e,o}function oo(e){Q?.teardown(!1);let t=!1,o=document.createElement("div");o.setAttribute(R,""),o.setAttribute("dir","ltr"),o.popover="manual",o.style.cssText=`position:fixed;inset:0;width:auto;height:auto;margin:0;border:0;padding:0;overflow:visible;background:transparent;color:inherit;z-index:${ln};pointer-events:none`,un(o,ve);let a=o.attachShadow({mode:"closed"}),l=new CSSStyleSheet;l.replaceSync(Gt),a.adoptedStyleSheets=[l];let d=document.createElement("div");d.setAttribute(R,""),d.setAttribute("dir","ltr"),d.className="fixed inset-0 font-sans text-foreground",d.style.cssText="pointer-events:none";let s=new CSSStyleSheet;s.replaceSync(`[${R}]::backdrop { display:none !important; } html[data-zerux-annotation-tool] body, html[data-zerux-annotation-tool] body * { cursor: crosshair !important; } [${R}], [${R}] * { cursor: default !important; } [${R}] input[type=number]::-webkit-inner-spin-button, [${R}] input[type=number]::-webkit-outer-spin-button { appearance:none; margin:0; }`),document.adoptedStyleSheets=[...document.adoptedStyleSheets,s],a.appendChild(d);let h=Ke(we,ot),k=Ke(we,ot);d.append(h,k);let A=null,I=()=>{A=null,h.style.display="none"},O=document.createElementNS("http://www.w3.org/2000/svg","svg");O.setAttribute(R,""),O.setAttribute("width","100%"),O.setAttribute("height","100%"),O.style.cssText="position:fixed;inset:0;overflow:visible;pointer-events:none",O.style.zIndex=String(ct),d.appendChild(O);let z=document.createElement("div");z.setAttribute(R,""),z.className="pointer-events-auto fixed top-2.5 left-1/2 flex -translate-x-1/2 gap-0.5 rounded-lg border border-border bg-popover/95 p-1 text-popover-foreground shadow-lg backdrop-blur-xl",z.style.zIndex=String(dn),d.appendChild(z);let b=document.createElement("div");b.setAttribute(R,""),b.className="pointer-events-auto fixed hidden max-h-[calc(100vh-16px)] w-[min(360px,calc(100vw-16px))] flex-col overflow-hidden rounded-xl border border-border bg-popover/96 text-popover-foreground shadow-2xl backdrop-blur-xl",b.style.zIndex=String(dn),d.appendChild(b);let G=document.createElement("div");G.className="flex items-start gap-2 p-2";let P=Ie("","Expand annotation editor");P.setAttribute("aria-label","Expand annotation editor"),P.setAttribute("aria-expanded","false"),P.className+=" h-8 w-8 shrink-0 bg-muted p-0 text-muted-foreground hover:bg-accent hover:text-accent-foreground",P.replaceChildren(oe(document,["svg",{viewBox:"0 0 20 20",width:"15",height:"15","aria-hidden":"true"},[["path",{d:"M4 5h12M4 10h12M4 15h12M7 3v4M13 8v4M9 13v4",fill:"none",stroke:"currentColor","stroke-width":"1.6","stroke-linecap":"round"}]]])),G.appendChild(P);let S=document.createElement("textarea");S.placeholder="Describe the change\u2026",S.setAttribute("dir","auto"),S.rows=1,S.className="min-h-8 max-h-24 min-w-0 flex-1 resize-none overflow-y-hidden border-0 border-b border-b-transparent bg-transparent px-0 py-1.5 font-sans text-sm leading-5 text-foreground outline-none ring-0 placeholder:text-muted-foreground focus:border-b-primary focus:outline-none focus:ring-0",G.appendChild(S);let v=document.createElement("button");v.type="button",v.textContent="\u283F",v.title="Drag annotation editor",v.className="hidden h-8 w-6 shrink-0 cursor-grab select-none border-0 bg-transparent p-0 font-sans text-lg font-bold leading-5 text-muted-foreground",G.appendChild(v);let F=Ie("Attach","Attach annotation and screenshot (Enter)"),ce=()=>{F.title=e?"Attach annotation and screenshot (Enter). Send with Cmd/Ctrl+Enter.":"Attach annotation and screenshot (Enter)"};ce(),F.className+=" h-8 shrink-0 border-primary bg-primary px-3 text-primary-foreground shadow-sm hover:bg-primary/90",G.appendChild(F),b.append(G);let C=document.createElement("div");C.className="hidden max-h-[min(176px,calc(100vh-180px))] overflow-auto border-t border-border bg-muted/40 px-3",b.appendChild(C);let w=new Map,M=[],K=[],j=new Map,ue=new Map,ie=document.contentType==="application/pdf",B=ie?document.createElement("div"):null;B&&(B.setAttribute(yn,""),B.tabIndex=-1,B.style.cssText=`position:fixed;inset:0;z-index:${ln-1};cursor:crosshair;outline:none`);let x=ie?"marquee":"select",T=null,E=null,ae=!1,_=!1,pe=!1,q=null,H=null,V=null,u=()=>{S.style.height="auto";let r=Math.min(S.scrollHeight,96);S.style.height=`${r}px`,S.style.overflowY=S.scrollHeight>96?"auto":"hidden",ke()};S.addEventListener("input",u);let m=()=>{let n=w.size>0||M.length>0||K.length>0;b.style.display=n?"flex":"none",F.disabled=!n||ae,F.style.opacity=n?"1":"0.45",P.disabled=!n,C.style.display=_&&w.size>0?"grid":"none",ke(),n&&!pe&&(pe=!0,window.setTimeout(()=>S.focus({preventScroll:!0}),0))},W=()=>{for(let[n,r]of ue){let i=n===x;r.classList.toggle("bg-primary/10",i),r.classList.toggle("text-primary",i),r.classList.toggle("text-foreground",!i)}x!=="select"&&I(),x!=="marquee"&&(k.style.display="none"),document.documentElement.setAttribute("data-zerux-annotation-tool",x)},mt=n=>{let r=document.createElement("div").style;return r.setProperty(n,"initial"),r.length>0?Array.from(r):[n]},ht=n=>{if(n.baselineCssText===null||!(n.element instanceof HTMLElement||n.element instanceof SVGElement))return;let{style:r}=n.element,i=document.createElement("div").style;i.cssText=n.baselineCssText;let c=new Set(Array.from(n.editedProperties).flatMap(mt));for(let p of c)r.removeProperty(p);for(let[,p=""]of i.cssText.matchAll(/(?:^|;\s*)(-?-?[a-z][\w-]*):/gi)){let f=i.getPropertyValue(p);!f||!mt(p).some(y=>c.has(y))||r.setProperty(p,f,i.getPropertyPriority(p))}},$e=n=>{ht(n),w.delete(n.element),n.outline.remove(),n.label.remove();for(let[r,i]of j)i.targetId===n.id&&j.delete(r)},ft=n=>{if(w.has(n))return;let r={id:Me("element"),element:n,outline:Ke(we,ot),label:Jn(),baselineCssText:null,editedProperties:new Set,rect:at(n.getBoundingClientRect())};w.set(n,r),d.append(r.outline,r.label),it(r),_&&(C.style.display="grid",yt())},En=(n,r)=>{let i=w.get(n);if(i)$e(i);else{if(!r)for(let c of Array.from(w.values()))$e(c);ft(n)}m()},N=(n,r)=>{for(let i of w.values()){if(!(i.element instanceof HTMLElement||i.element instanceof SVGElement))continue;i.baselineCssText??=i.element.style.cssText,i.editedProperties.add(n);let c=`${i.id}:${n}`,p=j.get(c)?.previousValue??getComputedStyle(i.element).getPropertyValue(n).trim();i.element.style.setProperty(n,r,"important"),j.set(c,{targetId:i.id,selector:null,property:n,previousValue:p,value:r}),it(i)}},me=He(),xe=He(),Ee=He(),ze=He();C.append(me,xe,Ee,ze);let se=document.createElement("select");for(let n of["inherit","system-ui","sans-serif","serif","monospace"]){let r=document.createElement("option");r.value=n,r.textContent=n,se.appendChild(r)}se.addEventListener("change",()=>N("font-family",se.value)),me.appendChild(Z("Font",se));let J=be("px","16");J.min="1",J.max="300",J.addEventListener("input",()=>{J.value&&N("font-size",`${J.value}px`)}),me.appendChild(Z("Font size",J));let he=document.createElement("select");for(let n of["300","400","500","600","700","800","900"]){let r=document.createElement("option");r.value=n,r.textContent=n,he.appendChild(r)}he.addEventListener("change",()=>N("font-weight",he.value)),me.appendChild(Z("Font weight",he));let ee=document.createElement("input");ee.type="text",ee.placeholder="normal / 1.4",ee.addEventListener("change",()=>{ee.value.trim()&&N("line-height",ee.value.trim())}),me.appendChild(Z("Line height",ee));let Fe=(n,r,i)=>{let c=document.createElement("label");c.className="grid min-h-7 grid-cols-[82px_minmax(0,1fr)] items-center gap-2 font-sans text-xs font-medium text-muted-foreground";let p=document.createElement("span");p.textContent=n;let f=document.createElement("div");f.className="grid h-7 grid-cols-[22px_minmax(0,1fr)] items-center gap-1 rounded-md border border-input bg-background px-1 shadow-xs";let y=document.createElement("input");y.type="color",y.setAttribute("aria-label",n),y.style.cssText="width:20px;height:20px;padding:0;border:0;border-radius:5px;overflow:hidden;background:transparent;cursor:pointer";let L=document.createElement("input");return L.type="text",L.setAttribute("aria-label",`${n} value`),L.className="min-w-0 w-full border-0 bg-transparent font-mono text-xs text-foreground outline-none",y.addEventListener("input",()=>{L.value=y.value,N(r,y.value)}),L.addEventListener("change",()=>{let X=L.value.trim();X&&(N(r,X),/^#[0-9a-f]{6}$/i.test(X)&&(y.value=X))}),f.append(y,L),c.append(p,f),i.appendChild(c),{row:c,color:y,text:L}},kn=Fe("Text color","color",xe),Sn=Fe("Background","background-color",xe),U=document.createElement("input");U.type="range",U.min="0",U.max="1",U.step="0.05",U.value="1",U.style.accentColor=we,U.addEventListener("input",()=>N("opacity",U.value)),xe.appendChild(Z("Opacity",U));let te=be("px","0");te.min="0",te.max="300",te.addEventListener("input",()=>{te.value&&N("border-radius",`${te.value}px`)}),Ee.appendChild(Z("Radius",te));let An=Fe("Border color","border-color",Ee),ne=be("px","0");ne.min="0",ne.max="100",ne.addEventListener("input",()=>{ne.value&&(N("border-style","solid"),N("border-width",`${ne.value}px`))}),Ee.appendChild(Z("Border width",ne));let Be=document.createElement("div");Be.style.cssText="display:grid;grid-template-columns:82px minmax(0,1fr);gap:8px;align-items:center";let Ue=document.createElement("div");Ue.className="grid gap-2 font-sans text-xs font-medium text-muted-foreground";for(let n of["Width","Height"]){let r=document.createElement("span");r.textContent=n,Ue.appendChild(r)}let Ye=document.createElement("div");Ye.style.cssText="position:relative;display:grid;gap:3px;padding-left:22px";let le=be("px","auto"),de=be("px","auto");lt(le),lt(de);let D=Ie("","Lock aspect ratio");D.setAttribute("aria-pressed","true"),D.style.cssText+=";position:absolute;left:0;top:50%;transform:translateY(-50%);width:18px;height:38px;padding:0",D.className+=" bg-primary/10 text-primary",Ye.append(dt(le),dt(de),D),Be.append(Ue,Ye),ze.appendChild(Be);let Y=!0,fe=1,gt=()=>{D.replaceChildren(oe(document,["svg",{viewBox:"0 0 20 20",width:"14",height:"14","aria-hidden":"true"},[["path",{d:Y?"M8 6.5 9.5 5A3.5 3.5 0 0 1 14.5 10l-1.5 1.5M12 13.5 10.5 15A3.5 3.5 0 0 1 5.5 10L7 8.5M7.5 12.5l5-5":"m6 6 8 8M8 6.5 9.5 5A3.5 3.5 0 0 1 14 9M12 13.5 10.5 15A3.5 3.5 0 0 1 6 11",fill:"none",stroke:"currentColor","stroke-width":"1.7","stroke-linecap":"round"}]]])),D.setAttribute("aria-pressed",String(Y)),D.classList.toggle("bg-primary/10",Y),D.classList.toggle("text-primary",Y),D.classList.toggle("bg-muted",!Y),D.classList.toggle("text-muted-foreground",!Y)};D.addEventListener("click",()=>{Y=!Y,gt()}),le.addEventListener("input",()=>{let n=Number(le.value);if(!(!Number.isFinite(n)||n<=0)&&(N("width",`${n}px`),Y&&fe>0)){let r=Math.max(1,Math.round(n/fe));de.value=String(r),N("height",`${r}px`)}}),de.addEventListener("input",()=>{let n=Number(de.value);if(!(!Number.isFinite(n)||n<=0)&&(N("height",`${n}px`),Y&&fe>0)){let r=Math.max(1,Math.round(n*fe));le.value=String(r),N("width",`${r}px`)}}),gt();let Xe=(n,r,i)=>{let c=document.createElement("input");return c.type="text",c.placeholder=i,c.addEventListener("change",()=>{c.value.trim()&&N(r,c.value.trim())}),ze.appendChild(Z(n,c)),c},Pn=Xe("Padding","padding","0 0 0 0"),Ln=Xe("Margin","margin","0 0 0 0"),Cn=Xe("Gap","gap","0px"),yt=()=>{let n=w.values().next().value;if(!n)return;let r=getComputedStyle(n.element),i=n.element.getBoundingClientRect();fe=i.height>0?i.width/i.height:1,le.value=String(Math.round(i.width)),de.value=String(Math.round(i.height)),J.value=String(Math.round(Number.parseFloat(r.fontSize)||16)),he.value=r.fontWeight.match(/^[0-9]+$/)?r.fontWeight:"400",ee.value=r.lineHeight,se.value=Array.from(se.options).some(c=>c.value===r.fontFamily)?r.fontFamily:"inherit",kn.text.value=r.color,Sn.text.value=r.backgroundColor,An.text.value=r.borderColor,U.value=r.opacity,te.value=String(Math.round(Number.parseFloat(r.borderRadius)||0)),ne.value=String(Math.round(Number.parseFloat(r.borderWidth)||0)),Pn.value=r.padding,Ln.value=r.margin,Cn.value=r.gap==="normal"?"0px":r.gap},Tn=[["select","Select","Select elements (V)"],["marquee","Region","Draw a region or marquee-select elements (R)"],["draw","Draw","Draw freehand (D)"],["erase","Erase","Remove an annotation target (E)"]];for(let[n,r,i]of Tn){let c=Ie(r,i);c.className+=" h-8 px-2.5 text-sm",c.addEventListener("click",()=>{x=n,W()}),ue.set(n,c),z.appendChild(c)}let Nn=(n,r)=>{let c=b.getBoundingClientRect();return{left:Math.min(Math.max(8,n),Math.max(8,window.innerWidth-c.width-8)),top:Math.min(Math.max(8,r),Math.max(8,window.innerHeight-c.height-8))}},Ge=n=>{let r=Nn(n.left,n.top);b.style.left=`${r.left}px`,b.style.top=`${r.top}px`,b.style.right="auto",b.style.bottom="auto",_&&(q=r)},Rn=()=>mn([...Array.from(w.values(),n=>st(n.element)).filter(n=>n.width>0&&n.height>0),...M.map(n=>n.rect),...K.map(n=>n.bounds)],0),Mn=()=>{let n=Rn();if(!n)return;let r=b.getBoundingClientRect(),i=8,c=[{left:n.x+n.width+i,top:n.y},{left:n.x-r.width-i,top:n.y},{left:n.x+n.width-r.width,top:n.y+n.height+i},{left:n.x+n.width-r.width,top:n.y-r.height-i}],p=y=>Math.max(0,-y.left)+Math.max(0,-y.top)+Math.max(0,y.left+r.width-window.innerWidth)+Math.max(0,y.top+r.height-window.innerHeight),f=c.reduce((y,L)=>p(L)<p(y)?L:y);Ge(f)};function ke(){V!==null&&window.cancelAnimationFrame(V),V=window.requestAnimationFrame(()=>{V=null,b.style.display!=="none"&&(_&&q?Ge(q):Mn())})}P.addEventListener("click",()=>{if(w.size!==0){if(_)_=!1,q=null,C.style.display="none",v.style.display="none",P.setAttribute("aria-expanded","false"),P.title="Expand annotation editor",P.setAttribute("aria-label","Expand annotation editor");else{let n=b.getBoundingClientRect();_=!0,q={left:n.left,top:n.top},C.style.display=w.size>0?"grid":"none",v.style.display="block",P.setAttribute("aria-expanded","true"),P.title="Collapse annotation editor",P.setAttribute("aria-label","Collapse annotation editor"),w.size>0&&yt()}ke()}});let wt=n=>{if(n.button!==0||!_)return;let r=b.getBoundingClientRect();H={pointerId:n.pointerId,offsetX:n.clientX-r.left,offsetY:n.clientY-r.top},v.setPointerCapture(n.pointerId),v.style.cursor="grabbing",n.preventDefault(),n.stopPropagation()},bt=n=>{!H||H.pointerId!==n.pointerId||(Ge({left:n.clientX-H.offsetX,top:n.clientY-H.offsetY}),n.preventDefault(),n.stopPropagation())},Se=n=>{!H||H.pointerId!==n.pointerId||(H=null,v.style.cursor="grab",v.hasPointerCapture(n.pointerId)&&v.releasePointerCapture(n.pointerId),n.preventDefault(),n.stopPropagation())};v.addEventListener("pointerdown",wt),v.addEventListener("pointermove",bt),v.addEventListener("pointerup",Se),v.addEventListener("pointercancel",Se);let vt=()=>{if(A===null)return;let n=hn(A.x,A.y);n?Oe(h,st(n)):h.style.display="none"},Ae=()=>{for(let n of w.values())it(n);vt(),ke()},xt=()=>{for(let n of w.values())n.element.isConnected||(n.rect={x:0,y:0,width:0,height:0});Ae()},Et=new ResizeObserver(Ae),Kn=(n,r)=>{for(let p of Array.from(w.values()).toReversed()){let f=p.element.getBoundingClientRect();if(n>=f.left&&n<=f.right&&r>=f.top&&r<=f.bottom)return $e(p),m(),!0}let i=M.findIndex(p=>n>=p.rect.x&&n<=p.rect.x+p.rect.width&&r>=p.rect.y&&r<=p.rect.y+p.rect.height);if(i>=0){let[p]=M.splice(i,1);return d.querySelector(`[data-region-id="${p?.id}"]`)?.remove(),m(),!0}let c=K.findIndex(p=>n>=p.bounds.x&&n<=p.bounds.x+p.bounds.width&&r>=p.bounds.y&&r<=p.bounds.y+p.bounds.height);if(c>=0){let[p]=K.splice(c,1);return O.querySelector(`[data-stroke-id="${p?.id}"]`)?.remove(),m(),!0}return!1},_n=n=>{let r=Array.from(document.querySelectorAll("body *")).filter(i=>!re(i)).map(i=>({element:i,rect:i.getBoundingClientRect()})).filter(({rect:i})=>i.width<2||i.height<2?!1:!(i.right<n.x||i.left>n.x+n.width||i.bottom<n.y||i.top>n.y+n.height)).filter(({element:i,rect:c})=>{let p=c.left+c.width/2,f=c.top+c.height/2;return p>=n.x&&p<=n.x+n.width&&f>=n.y&&f<=n.y+n.height&&(i.children.length===0||i instanceof HTMLButtonElement||i instanceof HTMLAnchorElement||i.getAttribute("role")==="button")}).sort((i,c)=>i.rect.width*i.rect.height-c.rect.width*c.rect.height).slice(0,Gn);for(let i of r)ft(i.element);return r.length},kt=n=>{if(re(n.target)){I();return}if(x==="select"&&T===null){A={x:n.clientX,y:n.clientY},vt();return}if(I(),x==="marquee"&&T){Oe(k,pn(T.x,T.y,n.clientX,n.clientY));return}if(x==="draw"&&E){let r=Ut(E.geometry,{x:n.clientX,y:n.clientY});E.target.bounds=Xt(E.geometry,E.target.width),r!==null&&(E.path.setAttribute("d",r),E.path=E.group.appendChild(document.createElementNS("http://www.w3.org/2000/svg","path"))),E.path.setAttribute("d",Yt(E.geometry))}},St=n=>{if(!(n.button!==0||re(n.target))){if(n.preventDefault(),n.stopPropagation(),x==="select"){let r=hn(n.clientX,n.clientY);r&&En(r,n.shiftKey);return}if(x==="erase"){Kn(n.clientX,n.clientY);return}if(T={x:n.clientX,y:n.clientY},x==="draw"){let r=Bt(T),i={id:Me("stroke"),color:ve?.primary??"#2563eb",width:4,points:r.points,bounds:{x:T.x,y:T.y,width:1,height:1}},c=document.createElementNS("http://www.w3.org/2000/svg","g");c.setAttribute(R,""),c.setAttribute("data-stroke-id",i.id),c.setAttribute("fill","none"),c.setAttribute("stroke",i.color),c.setAttribute("stroke-width",String(i.width)),c.setAttribute("stroke-linecap","round"),c.setAttribute("stroke-linejoin","round");let p=c.appendChild(document.createElementNS("http://www.w3.org/2000/svg","path"));O.appendChild(c),E={target:i,geometry:r,group:c,path:p}}}},At=n=>{if(T){if(n.preventDefault(),n.stopPropagation(),x==="marquee"){let r=pn(T.x,T.y,n.clientX,n.clientY);if(k.style.display="none",Zn(r)&&_n(r)===0){let c={id:Me("region"),rect:r};M.push(c);let p=Ke(we,"color-mix(in srgb, var(--zerux-primary) 6%, transparent)");p.setAttribute("data-region-id",c.id),Oe(p,r),d.appendChild(p)}}else x==="draw"&&E&&(E.target.points.length>1?K.push(E.target):E.group.remove(),E=null);T=null,m()}},Pt=n=>{re(n.target)||(n.preventDefault(),n.stopPropagation())},Lt=n=>n.stopPropagation(),Ct=n=>{n.relatedTarget instanceof Element&&re(n.relatedTarget)&&n.stopPropagation()},Pe=[],je=()=>{let n=a.activeElement,r=document.activeElement?.closest("dialog:modal")??Pe.findLast(i=>i.matches(":modal"))??Array.from(document.querySelectorAll("dialog:modal")).at(-1)??document.documentElement;o.parentElement!==r&&r.appendChild(o),o.matches(":popover-open")&&o.hidePopover(),o.showPopover(),n instanceof HTMLElement&&!n.matches(":focus")&&n.focus({preventScroll:!0})},Tt=n=>{let r=n.target;if(r!==o){if(r instanceof HTMLDialogElement){let i=Pe.indexOf(r);i!==-1&&Pe.splice(i,1),r.matches(":modal")&&Pe.push(r)}je()}},Nt=new MutationObserver(()=>{(!o.isConnected||!o.matches(":popover-open"))&&je()}),Rt=n=>{n.relatedTarget===null&&I()},Mt=()=>{I()},In=()=>{for(let n of w.values())ht(n)},ge=n=>{if(!t){t=!0,Et.disconnect(),In(),window.removeEventListener("pointermove",kt,!0),window.removeEventListener("pointerdown",St,!0),window.removeEventListener("pointerup",At,!0),window.removeEventListener("pointerout",Rt,!0),window.removeEventListener("click",Pt,!0),window.removeEventListener("blur",Mt),window.removeEventListener("keydown",Ve,!0),window.removeEventListener("scroll",xt,!0),window.removeEventListener("resize",Ae),v.removeEventListener("pointerdown",wt),v.removeEventListener("pointermove",bt),v.removeEventListener("pointerup",Se),v.removeEventListener("pointercancel",Se);for(let r of cn)o.removeEventListener(r,Lt);window.removeEventListener("toggle",Tt,!0),Nt.disconnect(),document.documentElement.removeEventListener("focusout",Ct),V!==null&&window.cancelAnimationFrame(V),g.off(Ne,Kt),g.off(tt,_t),document.documentElement.removeAttribute("data-zerux-annotation-tool"),document.adoptedStyleSheets=document.adoptedStyleSheets.filter(r=>r!==s),B?.remove(),o.remove(),Q=null,n&&g.send(et,null)}},Kt=()=>ge(!1),_t=()=>ge(!1),Ve=n=>{if(n.key==="Escape"&&!n.isComposing){n.preventDefault(),n.stopPropagation(),ge(!0);return}if(a.activeElement?.matches("input, textarea, select"))return;let r=new RegExp("^\\p{L}$","u").test(n.key)?qe(n):new Set;if(r.has("v"))x="select";else if(r.has("r"))x="marquee";else if(r.has("d"))x="draw";else if(r.has("e"))x="erase";else return;W()},It=n=>{if(n==="send"&&!e||ae||w.size===0&&M.length===0&&K.length===0)return;ae=!0,F.disabled=!0,F.textContent="Capturing\u2026";let r=S.value.trim(),i=[...M],c=[...K],p=Array.from(j.values(),f=>({...f}));Promise.all(Array.from(w.values()).map(async f=>{let y=await no(f.element);for(let L of p)L.targetId===f.id&&y.selector!==null&&(L.selector=y.selector);return{id:f.id,element:y,rect:f.element.isConnected?at(f.element.getBoundingClientRect()):f.rect}})).then(f=>{if(t)return;let y={id:Me("annotation"),pageUrl:ye(location.href,location.origin),pageTitle:document.title?.trim()||null,comment:r,elements:f,regions:i,strokes:c,styleChanges:p,screenshot:null,createdAt:new Date().toISOString()};b.style.display="none",z.style.display="none",I();let L=mn([...f.map(X=>X.rect),...i.map(X=>X.rect),...c.map(X=>X.bounds)]);g.send(et,y,L,n==="send"&&!e?"attach":n,window.devicePixelRatio)}).catch(()=>{ge(!0)})};F.addEventListener("click",n=>{n.isTrusted&&It("attach")});let Hn=n=>{if(n.type!=="keydown"||(Ve(n),n.cancelBubble))return;let r=a.activeElement===S?Ft(n,e):null;r&&(n.preventDefault(),It(r))};window.addEventListener("pointermove",kt,{capture:!0,passive:!1}),window.addEventListener("pointerdown",St,{capture:!0,passive:!1}),window.addEventListener("pointerup",At,{capture:!0,passive:!1}),window.addEventListener("pointerout",Rt,{capture:!0,passive:!0}),window.addEventListener("click",Pt,{capture:!0,passive:!1}),window.addEventListener("blur",Mt),window.addEventListener("keydown",Ve,{capture:!0}),window.addEventListener("scroll",xt,{capture:!0,passive:!0}),window.addEventListener("resize",Ae,{passive:!0});for(let n of cn)o.addEventListener(n,Lt,{passive:!0});document.documentElement.addEventListener("focusout",Ct),g.on(Ne,Kt),g.on(tt,_t),B&&(document.documentElement.appendChild(B),B.focus({preventScroll:!0})),je(),window.addEventListener("toggle",Tt,!0),Nt.observe(document.documentElement,{childList:!0,subtree:!0}),Et.observe(document.documentElement),W(),m(),Q={teardown:ge,applyTheme:n=>un(o,n),setSendEnabled:n=>{e=n,ce()},handleOverlayKey:Hn}}g.on(Qt,(e,t,o)=>{t&&(ve=t),oo(o===!0)});g.on(en,(e,t)=>{Q?.setSendEnabled(t===!0)});g.on(Jt,(e,t)=>{ve=t,$?.setTheme(t),Q?.applyTheme(t)});g.on(Ne,()=>Q?.teardown(!1));var wn=new Set(["preview.find","preview.zoomIn","preview.zoomOut","preview.resetZoom"]),bn=[];g.on("zerux:shortcuts",(e,t)=>{bn=t});var vn=e=>{if(!(!e.isTrusted||e.isComposing))return e.code==="KeyR"&&e.metaKey&&!e.ctrlKey&&!e.altKey&&!e.shiftKey?"reload":bn.find(({shortcut:t})=>Dt(e,t,"MacIntel"))?.command},xn=(e,t)=>{e.preventDefault(),e.stopImmediatePropagation(),e.repeat||g.send("zerux:command",t)};window.addEventListener("keydown",e=>{let t=vn(e);t!==void 0&&!wn.has(t)&&xn(e,t)},!0);window.addEventListener("keydown",e=>{let t=e.defaultPrevented?void 0:vn(e);t!==void 0&&wn.has(t)&&xn(e,t)});window.addEventListener("load",()=>{if(!/^https?:$/u.test(location.protocol))return;let t=[...document.querySelectorAll('link[rel~="icon" i]')].map(o=>o.href).filter(o=>/^(https?|data):/u.test(o));g.send("zerux:icons",[...t.slice(0,8),new URL("/favicon.ico",location.href).href])});g.send("zerux:ready");})();
