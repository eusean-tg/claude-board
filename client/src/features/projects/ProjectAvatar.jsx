import Avatar from 'boring-avatars';
import { AVATAR_COLORS } from '../../lib/constants';

export const OPENMARKET_PROJECT_AVATAR = 'openmarket';

/**
 * Render a persisted project avatar. Built-in variants use boring-avatars;
 * branded variants live here so every project surface stays in sync.
 */
export default function ProjectAvatar({ size, name, icon = 'marble' }) {
  if (icon !== OPENMARKET_PROJECT_AVATAR) {
    return <Avatar size={size} name={name} variant={icon} colors={AVATAR_COLORS} />;
  }

  return (
    <span
      data-testid="openmarket-project-avatar"
      aria-hidden="true"
      className="flex items-center justify-center overflow-hidden rounded-[22%] bg-[#1d1812] text-[#d97757]"
      style={{ width: size, height: size }}
    >
      <svg width="78%" height="78%" viewBox="0 0 1024 1024" fill="none" xmlns="http://www.w3.org/2000/svg">
        <path
          fillRule="evenodd"
          clipRule="evenodd"
          d="M510.488 217.35C503.789 237.358 497.605 257.974 493.009 277.784C478.693 339.481 531.307 388.755 592.751 373.388C673.416 353.214 722.525 289.058 754.573 227.208C773.171 191.314 823.817 190.366 836.097 228.882C999.138 740.268 538.587 962.71 342.127 878.969C-16.0522 726.296 201.152 314.959 456.863 166.971C490.11 147.73 522.685 180.926 510.488 217.35ZM291.875 523.438a42.391 42.391 0 1 0 84.782 0 42.391 42.391 0 1 0-84.782 0ZM475.594 523.438a42.391 42.391 0 1 0 84.782 0 42.391 42.391 0 1 0-84.782 0Z"
          fill="currentColor"
        />
      </svg>
    </span>
  );
}
