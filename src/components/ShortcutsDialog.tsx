import { useEffect, useRef } from 'react'
import { Keyboard, X } from 'lucide-react'
import { formatShortcutTooltip, isMacPlatform, useModalFocusTrap } from '../lib/dom'
import { useI18n } from '../lib/i18n'

export interface ShortcutsDialogProps {
  onClose: () => void
}

export function ShortcutsDialog({ onClose }: ShortcutsDialogProps) {
  const { t } = useI18n()
  const isMac = isMacPlatform()
  const dialogRef = useRef<HTMLElement | null>(null)
  const closeButtonRef = useRef<HTMLButtonElement | null>(null)

  useModalFocusTrap(dialogRef, { initialFocusRef: closeButtonRef })

  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      if (
        event.code === 'Escape' ||
        (event.key === '?' && !event.ctrlKey && !event.metaKey && !event.altKey && !event.repeat)
      ) {
        event.preventDefault()
        event.stopPropagation()
        onClose()
      }
    }
    window.addEventListener('keydown', onKeyDown, true)
    return () => window.removeEventListener('keydown', onKeyDown, true)
  }, [onClose])

  const rows: { id: string; keys: string; desc: string }[] = [
    { id: 'play', keys: t.keySpace, desc: t.helpRowPlay },
    { id: 'seam', keys: 'S', desc: t.helpRowSeam },
    { id: 'mute', keys: 'M', desc: t.helpRowMute },
    { id: 'candidates', keys: '1–8', desc: t.helpRowCandidates },
    { id: 'open', keys: 'Ctrl+O', desc: t.helpRowOpen },
    { id: 'export', keys: 'Ctrl+S', desc: t.helpRowExport },
    { id: 'zoom', keys: `${t.keyWheel} / + / - / 0`, desc: t.helpRowZoom },
    { id: 'pan', keys: t.keyShiftWheel, desc: t.helpRowPan },
  ]

  return (
    <div
      className="modal-backdrop modal-backdrop--confirm"
      role="presentation"
      onMouseDown={(event) => {
        if (event.target === event.currentTarget) onClose()
      }}
    >
      <section
        ref={dialogRef}
        className="confirm-modal shortcuts-modal"
        role="dialog"
        aria-modal="true"
        aria-labelledby="shortcuts-dialog-title"
        aria-describedby="shortcuts-dialog-desc"
        tabIndex={-1}
      >
        <header className="confirm-header">
          <div className="confirm-header-info">
            <span className="confirm-icon" aria-hidden="true">
              <Keyboard size={16} strokeWidth={1.85} />
            </span>
            <h2 id="shortcuts-dialog-title">{t.helpDialogTitle}</h2>
          </div>
          <button
            type="button"
            className="btn btn--ghost btn--icon"
            onClick={onClose}
            aria-label={t.helpDialogCloseAria}
          >
            <X size={15} strokeWidth={1.85} aria-hidden="true" />
          </button>
        </header>

        <div className="confirm-body">
          <p id="shortcuts-dialog-desc" className="confirm-desc">
            {t.helpDialogIntro}
          </p>
          <ul className="shortcuts-list">
            {rows.map((row) => (
              <li key={row.id} className="shortcuts-row">
                <kbd className="kbd">{formatShortcutTooltip(row.keys, isMac)}</kbd>
                <span>{row.desc}</span>
              </li>
            ))}
          </ul>
        </div>

        <footer className="confirm-footer">
          <button
            ref={closeButtonRef}
            type="button"
            className="btn btn--primary"
            onClick={onClose}
          >
            {t.helpDialogClose}
          </button>
        </footer>
      </section>
    </div>
  )
}