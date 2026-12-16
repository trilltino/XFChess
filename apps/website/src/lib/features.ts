/**
 * Tournaments stay off the public site until the game client ships them.
 * Build with VITE_TOURNAMENTS=true to bring the page, nav link and card back.
 */
export const TOURNAMENTS_ENABLED = import.meta.env.VITE_TOURNAMENTS === 'true';
