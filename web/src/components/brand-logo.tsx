import { useId } from "react";
import { cn } from "@/lib/utils";

/** 品牌标识（Logo G · T-Doc 负空间轻浮雕章）：首字母 T 与带分类页签刻度的文档主栏正负形融合，长春花靛蓝 #4a5cf0 轻柔渐变 + 0.20 顶缘内高光 + 1px 轻量垫影 */
export function BrandMark({ className }: { className?: string }) {
  const uid = useId().replace(/:/g, "");
  const lightId = `${uid}-l`;
  const darkId = `${uid}-d`;
  const rimId = `${uid}-r`;
  const cutId = `${uid}-c`;

  return (
    <svg
      aria-hidden="true"
      viewBox="0 0 64 64"
      fill="none"
      className={cn("size-7 shrink-0", className)}
    >
      <defs>
        <linearGradient id={lightId} x1="0" y1="0" x2="0" y2="64" gradientUnits="userSpaceOnUse">
          <stop offset="0%" stopColor="#5567f5" />
          <stop offset="100%" stopColor="#4354e6" />
        </linearGradient>
        <linearGradient id={darkId} x1="0" y1="0" x2="0" y2="64" gradientUnits="userSpaceOnUse">
          <stop offset="0%" stopColor="#697aff" />
          <stop offset="100%" stopColor="#4f60ee" />
        </linearGradient>
        <linearGradient id={rimId} x1="0" y1="0" x2="0" y2="64" gradientUnits="userSpaceOnUse">
          <stop offset="0%" stopColor="#ffffff" stopOpacity="0.20" />
          <stop offset="45%" stopColor="#ffffff" stopOpacity="0.02" />
          <stop offset="100%" stopColor="#182070" stopOpacity="0.16" />
        </linearGradient>
        <mask id={cutId} maskUnits="userSpaceOnUse">
          <rect width="64" height="64" fill="#ffffff" />
          <rect x="22" y="13" width="2" height="4" fill="#000000" />
          <rect x="33" y="13" width="2" height="4" fill="#000000" />
          <rect x="43" y="13" width="2" height="4" fill="#000000" />
        </mask>
      </defs>
      <rect width="64" height="64" rx="15" fill={`url(#${lightId})`} className="dark:hidden" />
      <rect width="64" height="64" rx="15" fill={`url(#${darkId})`} className="hidden dark:block" />
      <rect x="0.5" y="0.5" width="63" height="63" rx="14.5" stroke={`url(#${rimId})`} strokeWidth="1" />
      <g fill="#182070" opacity="0.13">
        <rect x="12" y="17" width="40" height="7" rx="3" />
        <rect x="27" y="22" width="10" height="30" rx="2.5" />
        <rect x="12" y="28" width="11" height="24" rx="3" />
        <rect x="41" y="28" width="11" height="15" rx="3" />
        <rect x="41" y="46" width="11" height="6" rx="3" />
      </g>
      <rect x="12" y="13" width="40" height="10" rx="3" fill="#ffffff" mask={`url(#${cutId})`} />
      <rect x="27" y="21" width="10" height="30" rx="2.5" fill="#ffffff" />
      <rect x="12" y="27" width="11" height="24" rx="3" fill="#c3cbff" />
      <rect x="41" y="27" width="11" height="15" rx="3" fill="#c3cbff" />
      <rect x="41" y="45" width="11" height="6" rx="3" fill="#6ee7b7" />
    </svg>
  );
}
