import { render, screen } from '@testing-library/svelte'
import { describe, expect, it } from 'vitest'
import App from './App.svelte'

describe('App', () => {
  it('mostra o nome do app', () => {
    render(App)
    expect(screen.getByRole('heading', { name: 'Triador' })).toBeTruthy()
  })
})
