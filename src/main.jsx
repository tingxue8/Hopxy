import React from 'react'
import { createRoot } from 'react-dom/client'
import App from './App.jsx'
import { installSelectionHighlight } from './selectionHighlight.js'
import './styles.css'

installSelectionHighlight()
createRoot(document.getElementById('root')).render(<App />)
