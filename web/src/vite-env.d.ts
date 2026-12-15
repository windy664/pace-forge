/// <reference types="vite/client" />
import type * as Leaflet from 'leaflet';

declare global {
  interface Window {
    L: typeof Leaflet;
  }
}
