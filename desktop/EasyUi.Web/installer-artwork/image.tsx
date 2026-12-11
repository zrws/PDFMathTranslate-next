import React from 'react';
import { createRoot } from 'react-dom/client';
import { MotionConfig } from 'framer-motion';
import { SpotlightCard } from '../src/components/ui/SpotlightCard';
import mark from '../src/assets/app-mark.png';
import '../src/styles/entry.css';

const dark = new URLSearchParams(location.search).has('dark');
document.documentElement.classList.toggle('dark', dark);
createRoot(document.getElementById('root')!).render(
  <MotionConfig reducedMotion="always">
    <div className="grid h-[628px] w-[328px] place-items-center overflow-hidden bg-linear-to-br from-sky-100 via-slate-50 to-blue-100 dark:from-slate-900 dark:via-slate-950 dark:to-blue-950">
      <SpotlightCard className="rounded-[2.5rem] border-white bg-white/80 p-8 shadow-lg dark:border-blue-300/15 dark:bg-slate-800/80">
        <img src={mark} alt="PDFMathTranslate" className="size-36" />
      </SpotlightCard>
    </div>
  </MotionConfig>
);
