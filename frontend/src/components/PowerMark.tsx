/** 机身电源键造型的标志：黑色圆键 + 细环 + 中心指示灯，灯色随性能模式变化 */
export function PowerMark({ className = "" }: { className?: string }) {
  return (
    <svg viewBox="0 0 48 48" className={className} role="img" aria-label="斗战者">
      <defs>
        <radialGradient id="pm-face" cx="50%" cy="38%" r="65%">
          <stop offset="0%" stopColor="#2b2e35" />
          <stop offset="100%" stopColor="#0c0d10" />
        </radialGradient>
        <linearGradient id="pm-ring" x1="0" y1="0" x2="0" y2="1">
          <stop offset="0%" stopColor="#7d8594" />
          <stop offset="100%" stopColor="#30343d" />
        </linearGradient>
        <radialGradient id="pm-glow">
          <stop offset="0%" stopColor="rgb(var(--accent))" stopOpacity="0.85" />
          <stop offset="100%" stopColor="rgb(var(--accent))" stopOpacity="0" />
        </radialGradient>
      </defs>
      <circle cx="24" cy="24" r="22" fill="#000" />
      <circle cx="24" cy="24" r="20.5" fill="url(#pm-face)" stroke="url(#pm-ring)" strokeWidth="1.5" />
      <circle cx="24" cy="24" r="13" fill="url(#pm-glow)" />
      <circle cx="24" cy="24" r="3.6" fill="rgb(var(--accent))" />
      <circle cx="24" cy="24" r="2.1" fill="#fff" />
    </svg>
  );
}
