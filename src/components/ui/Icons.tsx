import type { LucideIcon, LucideProps } from "lucide-react";
import {
  AlertCircle,
  AlertTriangle,
  ArrowDownUp,
  BookmarkPlus,
  Braces,
  Check,
  CheckCircle2,
  ChevronDown,
  ChevronRight,
  ChevronsDownUp,
  ChevronsUpDown,
  Clock,
  Cloud,
  CloudOff,
  Code2,
  Columns2,
  Cookie,
  Copy,
  FilePlus2,
  FileUp,
  Folder,
  FolderInput,
  FolderOpen,
  FolderPlus,
  Globe,
  History,
  Info,
  Keyboard,
  Layers,
  Lock,
  Maximize2,
  Minimize2,
  Monitor,
  Moon,
  MoreHorizontal,
  Palette,
  PanelLeftClose,
  PanelLeftOpen,
  Pencil,
  Pin,
  PinOff,
  Play,
  Plus,
  RefreshCw,
  RotateCcw,
  Rows2,
  Save,
  Search,
  Send,
  Settings,
  SlidersHorizontal,
  Sparkles,
  Sun,
  Terminal,
  Trash2,
  WifiOff,
  X,
} from "lucide-react";

export const DEFAULT_ICON_SIZE = 15;
export const DEFAULT_ICON_STROKE = 1.75;

export function Icon({
  icon: IconComp,
  size = DEFAULT_ICON_SIZE,
  strokeWidth = DEFAULT_ICON_STROKE,
  ...rest
}: { icon: LucideIcon } & LucideProps) {
  return <IconComp size={size} strokeWidth={strokeWidth} aria-hidden="true" {...rest} />;
}

export function BrandLogo({ size = 20 }: { size?: number }) {
  return (
    <svg
      aria-hidden="true"
      width={size}
      height={size}
      viewBox="0 0 28 28"
      fill="none"
      className="brand-logo-svg"
    >
      <path d="M3 9.5 15.5 2 25 9 13.2 22.5Z" fill="var(--accent)" />
      <path d="M15.5 2 13.2 22.5 25 9Z" fill="var(--accent-soft-strong, #818cf8)" fillOpacity="0.85" />
      <path d="m3 9.5 10.2 2.6L25 9M13.2 12.1 15.5 2" stroke="#fff" strokeWidth="1.4" strokeOpacity="0.9" />
      <path
        d="M13.2 22.5c-2.4 4.2-5.4 1.2-8.2 3.8"
        stroke="var(--accent)"
        strokeWidth="1.8"
        strokeLinecap="round"
      />
    </svg>
  );
}

export {
  AlertCircle,
  AlertTriangle,
  ArrowDownUp,
  BookmarkPlus,
  Braces,
  Check,
  CheckCircle2,
  ChevronDown,
  ChevronRight,
  ChevronsDownUp,
  ChevronsUpDown,
  Clock,
  Cloud,
  CloudOff,
  Code2,
  Columns2,
  Cookie,
  Copy,
  FilePlus2,
  FileUp,
  Folder,
  FolderInput,
  FolderOpen,
  FolderPlus,
  Globe,
  History,
  Info,
  Keyboard,
  Layers,
  Lock,
  Maximize2,
  Minimize2,
  Monitor,
  Moon,
  MoreHorizontal,
  Palette,
  PanelLeftClose,
  PanelLeftOpen,
  Pencil,
  Pin,
  PinOff,
  Play,
  Plus,
  RefreshCw,
  RotateCcw,
  Rows2,
  Save,
  Search,
  Send,
  Settings,
  SlidersHorizontal,
  Sparkles,
  Sun,
  Terminal,
  Trash2,
  WifiOff,
  X,
};
