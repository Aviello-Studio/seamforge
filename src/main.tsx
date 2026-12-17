import { StrictMode } from 'react'
import { createRoot } from 'react-dom/client'
import App from './App'
import { I18nProvider, preloadInitialLocale } from './lib/i18n'
import './styles.css'

async function bootstrap() {
  const rootEl = document.getElementById('root')
  if (!rootEl) {
    throw new Error('Missing #root mount element')
  }
  const initialLocale = await preloadInitialLocale()
  createRoot(rootEl).render(
    <StrictMode>
      <I18nProvider initialLocale={initialLocale}>
        <App />
      </I18nProvider>
    </StrictMode>,
  )
}

void bootstrap()
