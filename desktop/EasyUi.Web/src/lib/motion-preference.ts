import { useContext, useSyncExternalStore } from 'react';
import { MotionConfigContext } from 'framer-motion';

const preference = window.matchMedia('(prefers-reduced-motion: reduce)');
const subscribe = (notify: () => void) => {
  preference.addEventListener('change', notify);
  return () => preference.removeEventListener('change', notify);
};

// WebView2 can pick up a Windows accessibility change mid-session.
export function useSystemMotionReduced() {
  return useSyncExternalStore(subscribe, () => preference.matches);
}

// Also used by imperative animations and portals, which must honor the app setting.
export function useMotionReduced() {
  return Boolean(useContext(MotionConfigContext).skipAnimations);
}
