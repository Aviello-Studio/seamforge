import { memo, useEffect, useState } from 'react'
import { Copy, FolderOpen, Globe, Keyboard, Minus, Square, Trash2, X } from 'lucide-react'
import appIcon from '../assets/app-icon.svg'
import {
  closeWindow,
  isTauriRuntime,
  isWindowMaximized,
  minimizeWindow,
  toggleMaximizeWindow,
} from '../api/backend'
import type { AudioSummary } from '../api/types'
import { formatShortcutTooltip, isMacPlatform } from '../lib/dom'
import {
  formatChannelLabel,
  formatSampleRateLocalized,
  interpolate,
  isSupportedLocale,
  LOCALES,
  useI18n,
} from '../lib/i18n'
import type { StudioMode } from '../lib/useMixStudio'

export interface TitleBarProps {
  audio: AudioSummary | null
  studioMode?: StudioMode
  onChangeStudioMode?: (mode: StudioMode) => void
  onOpenFile: () => void
  onClearFile: () => void
  onShowHelp: () => void
  disabled?: boolean
}

export const TitleBar = memo(function TitleBar({
  audio,
  studioMode = 'loop',
  onChangeStudioMode,
  onOpenFile,
  onClearFile,
  onShowHelp,
  disabled = false,
}: TitleBarProps) {
  const { locale, setLocale, t } = useI18n()
  const isMac = isMacPlatform()
  const [isMaximized, setIsMaximized] = useState(false)

  useEffect(() => {
    if (!isTauriRuntime()) return
    let active = true
    let timerId = 0
    const syncMaximized = () => {
      void isWindowMaximized()
        .then((maximized) => {
          if (active) setIsMaximized(maximized)
        })
        .catch(() => undefined)
    }
    const onResize = () => {
      window.clearTimeout(timerId)
      timerId = window.setTimeout(syncMaximized, 100)
    }

    syncMaximized()
    window.addEventListener('resize', onResize)
    return () => {
      active = false
      window.clearTimeout(timerId)
      window.removeEventListener('resize', onResize)
    }
  }, [])

  const handleToggleMaximize = () => {
    void toggleMaximizeWindow()
      .then((maximized) => setIsMaximized(maximized))
      .catch((error) => {
        console.error('Failed to toggle window maximize state:', error)
      })
  }

  const channelLabel = audio === null ? '' : formatChannelLabel(audio.channels, locale)
  const specSummary =
    audio === null
      ? ''
      : [
          formatSampleRateLocalized(audio.sampleRate, locale),
          audio.bitDepth !== null ? interpolate(t.titlebarBitDepth, { bits: audio.bitDepth }) : null,
          channelLabel,
        ]
          .filter(Boolean)
          .join(' · ')

  const modeTabs: { mode: StudioMode; label: string }[] = [
    { mode: 'loop', label: t.studioModeLoop },
    { mode: 'transition', label: t.studioModeTransition },
    { mode: 'mashup', label: t.studioModeMashup },
  ]

  return (
    <header
      className={`titlebar ${audio && onChangeStudioMode ? 'titlebar--has-modes' : ''}`}
      data-tauri-drag-region
    >
      <div className="titlebar-brand" title="SeamForge — Aviello Studio" data-tauri-drag-region>
        <img
          src={appIcon}
          alt=""
          className="titlebar-emblem"
          width={20}
          height={20}
          draggable={false}
          aria-hidden="true"
        />
        <span className="titlebar-wordmark" data-tauri-drag-region>
          SeamForge
        </span>
        {audio === null && (
          <span className="titlebar-studio" data-tauri-drag-region>
            {t.titlebarStudio}
          </span>
        )}
      </div>

      {audio && onChangeStudioMode && (
        <nav className="titlebar-mode-tabs" aria-label={t.studioModeGroupAria}>
          {modeTabs.map((tab) => {
            const active = studioMode === tab.mode
            return (
              <button
                key={tab.mode}
                type="button"
                className={`titlebar-mode-tab ${active ? 'is-active' : ''}`}
                aria-pressed={active}
                disabled={disabled}
                onClick={() => onChangeStudioMode(tab.mode)}
              >
                {tab.label}
              </button>
            )
          })}
        </nav>
      )}

      <div className="titlebar-meta" data-tauri-drag-region>
        {audio && (
          <>
            <span
              className="titlebar-filename"
              title={`${audio.fileName} · ${specSummary}`}
              data-tauri-drag-region
            >
              {audio.fileName}
            </span>
            <span className="titlebar-specs" title={specSummary} data-tauri-drag-region>
              {specSummary}
            </span>
          </>
        )}
      </div>

      <div className="titlebar-actions">
        <button
          type="button"
          className="btn btn--ghost btn--icon titlebar-help-btn"
          onClick={onShowHelp}
          aria-label={t.titlebarHelpAria}
          title={formatShortcutTooltip(t.titlebarHelpTitle, isMac)}
        >
          <Keyboard size={14} strokeWidth={1.85} aria-hidden="true" />
        </button>

        <div className="titlebar-lang" title={t.titlebarLangLabel}>
          <Globe size={13} strokeWidth={1.85} className="titlebar-lang-icon" aria-hidden="true" />
          <select
            className="titlebar-lang-select"
            aria-label={t.titlebarLangLabel}
            value={locale}
            onChange={(event) => {
              if (isSupportedLocale(event.target.value)) {
                setLocale(event.target.value)
              }
            }}
          >
            {LOCALES.map((opt) => (
              <option key={opt.code} value={opt.code}>
                {opt.label}
              </option>
            ))}
          </select>
        </div>

        {audio && (
          <button
            type="button"
            className="btn btn--ghost titlebar-clear-btn"
            onClick={onClearFile}
            disabled={disabled}
            title={formatShortcutTooltip(t.titlebarClearTitle, isMac)}
          >
            <Trash2 size={14} strokeWidth={1.85} aria-hidden="true" />
            <span>{t.titlebarClear}</span>
          </button>
        )}

        <button
          type="button"
          className="btn btn--ghost titlebar-open-btn"
          onClick={onOpenFile}
          disabled={disabled}
          title={formatShortcutTooltip(t.titlebarOpenTitle, isMac)}
        >
          <FolderOpen size={14} strokeWidth={1.85} aria-hidden="true" />
          <span>{t.titlebarOpen}</span>
        </button>

        <div className="titlebar-window-controls" role="group" aria-label={t.titlebarWindowControls}>
          <button
            type="button"
            className="win-btn"
            onClick={() =>
              void minimizeWindow().catch((error) => {
                console.error('Failed to minimize window:', error)
              })
            }
            aria-label={t.titlebarMinimize}
            title={t.titlebarMinimize}
          >
            <Minus size={14} strokeWidth={1.75} aria-hidden="true" />
          </button>
          <button
            type="button"
            className="win-btn"
            onClick={handleToggleMaximize}
            aria-label={isMaximized ? t.titlebarRestoreAria : t.titlebarMaximizeAria}
            title={isMaximized ? t.titlebarRestore : t.titlebarMaximize}
          >
            {isMaximized ? (
              <Copy size={12} strokeWidth={1.75} aria-hidden="true" />
            ) : (
              <Square size={12} strokeWidth={1.75} aria-hidden="true" />
            )}
          </button>
          <button
            type="button"
            className="win-btn win-btn--close"
            onClick={() =>
              void closeWindow().catch((error) => {
                console.error('Failed to close window:', error)
              })
            }
            aria-label={t.titlebarClose}
            title={t.titlebarClose}
          >
            <X size={14} strokeWidth={1.75} aria-hidden="true" />
          </button>
        </div>
      </div>
    </header>
  )
})
