<#
.SYNOPSIS
    Mede o app no Windows: tempo até a janela aparecer e memória com a
    janela aberta e depois fechada (M1-13, metas da Arq 2).

.DESCRIPTION
    Abre o app, espera a janela principal, mede a memória privada em uso do
    processo do app e a soma com todos os processos filhos (os do WebView2),
    fecha a janela como o usuário faria e mede de novo. Com a janela fechada, o app tem de seguir
    vivo, só com o ícone perto do relógio, e sem nenhum processo do WebView2.

    A tabela sai na tela, no arquivo -Saida e, no GitHub Actions, no resumo
    do job. As metas são indicativas: estourar uma meta não falha o script.
    Falha só se a janela não aparecer, se o app fechar junto com a janela ou
    se o WebView2 continuar rodando depois de fechar.

.EXAMPLE
    ./scripts/medir-app.ps1 -Exe target/release/triador-app.exe
#>
param(
    [Parameter(Mandatory = $true)]
    [string] $Exe,
    [string] $Saida = "medidas-app.md",
    [int] $Rodadas = 2,
    [int] $Assentar = 10
)

$ErrorActionPreference = "Stop"
$br = [System.Globalization.CultureInfo]::GetCultureInfo("pt-BR")

# Metas da Arq 2.
$MetaAbrirSegundos = 1.5
$MetaFechadaMB = 40
$MetaAbertaMB = 250

function Get-Arvore([int] $Raiz) {
    $todos = Get-CimInstance Win32_Process
    $ids = @($Raiz)
    $novos = @($Raiz)
    while ($novos.Count -gt 0) {
        $filhos = @($todos | Where-Object { $novos -contains $_.ParentProcessId } | ForEach-Object { [int] $_.ProcessId })
        $novos = @($filhos | Where-Object { $ids -notcontains $_ })
        $ids += $novos
    }
    $todos | Where-Object { $ids -contains [int] $_.ProcessId }
}

# Memória privada em uso (private working set): a coluna "Memória" do
# Gerenciador de Tarefas. É a medida da meta (decisão do tech lead).
function Get-PrivadaEmUso([int[]] $Ids) {
    $contadores = Get-CimInstance Win32_PerfFormattedData_PerfProc_Process |
        Where-Object { $Ids -contains [int] $_.IDProcess }
    [double] (($contadores | Measure-Object -Property WorkingSetPrivate -Sum).Sum) / 1MB
}

function Measure-Memoria([int] $Raiz) {
    $arvore = @(Get-Arvore $Raiz)
    $ids = @($arvore | ForEach-Object { [int] $_.ProcessId })
    [pscustomobject]@{
        App       = Get-PrivadaEmUso @($Raiz)
        Total     = Get-PrivadaEmUso $ids
        Processos = $arvore.Count
        WebView   = @($arvore | Where-Object { $_.Name -like "msedgewebview2*" }).Count
    }
}

function Format-Numero([double] $Valor, [string] $Unidade) {
    "{0} {1}" -f $Valor.ToString("0.0", $br), $Unidade
}

function Format-Meta([double] $Valor, [double] $Meta) {
    if ($Valor -le $Meta) { "dentro" } else { "acima" }
}

$exe = (Resolve-Path $Exe).Path
$linhas = @()
$falhas = @()

for ($rodada = 1; $rodada -le $Rodadas; $rodada++) {
    $relogio = [System.Diagnostics.Stopwatch]::StartNew()
    $app = Start-Process -FilePath $exe -PassThru
    try {
        # Tempo até a janela principal existir e estar visível.
        while ($app.MainWindowHandle -eq 0) {
            if ($app.HasExited) { throw "o app fechou antes de mostrar a janela" }
            if ($relogio.Elapsed.TotalSeconds -gt 30) { throw "a janela não apareceu em 30 s" }
            Start-Sleep -Milliseconds 20
            $app.Refresh()
        }
        $abrir = $relogio.Elapsed.TotalSeconds

        # A janela aparece antes do WebView2 subir. Espera os processos dele
        # existirem (na partida a frio ele ainda cria a pasta de dados) e
        # depois dá um tempo para a memória assentar.
        $limite = [System.Diagnostics.Stopwatch]::StartNew()
        while ((Measure-Memoria $app.Id).WebView -eq 0) {
            if ($limite.Elapsed.TotalSeconds -gt 30) { throw "o WebView2 não subiu em 30 s" }
            Start-Sleep -Milliseconds 250
        }
        Start-Sleep -Seconds $Assentar
        $aberta = Measure-Memoria $app.Id

        # Fecha como o usuário: o X da janela manda WM_CLOSE.
        [void] $app.CloseMainWindow()
        $limite = [System.Diagnostics.Stopwatch]::StartNew()
        do {
            Start-Sleep -Milliseconds 250
            $fechada = Measure-Memoria $app.Id
        } while ($fechada.WebView -gt 0 -and $limite.Elapsed.TotalSeconds -lt 15)
        Start-Sleep -Seconds $Assentar
        $app.Refresh()
        if ($app.HasExited) {
            $falhas += "rodada ${rodada}: o app fechou junto com a janela"
            continue
        }
        $fechada = Measure-Memoria $app.Id
        if ($fechada.WebView -gt 0) {
            $falhas += "rodada ${rodada}: $($fechada.WebView) processo(s) do WebView2 seguem rodando com a janela fechada"
        }

        $linhas += "| $rodada | $($abrir.ToString('0.00', $br)) s ($(Format-Meta $abrir $MetaAbrirSegundos)) | " +
            "$(Format-Numero $aberta.App 'MB') | $(Format-Numero $aberta.Total 'MB') ($(Format-Meta $aberta.Total $MetaAbertaMB)) | $($aberta.Processos) | " +
            "$(Format-Numero $fechada.App 'MB') | $(Format-Numero $fechada.Total 'MB') ($(Format-Meta $fechada.Total $MetaFechadaMB)) | $($fechada.Processos) |"
    }
    finally {
        if (-not $app.HasExited) {
            # Encerra a árvore toda: o app e o que tiver sobrado do WebView2.
            & taskkill /PID $app.Id /T /F | Out-Null
        }
        Start-Sleep -Seconds 2
    }
}

$tabela = @(
    ""
    "### Medidas do app no Windows ($env:COMPUTERNAME)"
    ""
    "Metas da Arq 2: abrir em menos de $($MetaAbrirSegundos.ToString('0.0', $br)) s, menos de $MetaAbertaMB MB com a janela aberta e menos de $MetaFechadaMB MB com ela fechada. A memória é a privada em uso (a coluna Memória do Gerenciador de Tarefas): só do processo do app e o total com os processos do WebView2, que é o que a meta mede. Abrir é o tempo até a janela aparecer, antes do conteúdo. A 1ª rodada é a partida a frio."
    ""
    "| Rodada | Abrir | Aberta: app | Aberta: total | Processos | Fechada: app | Fechada: total | Processos |"
    "|---|---|---|---|---|---|---|---|"
) + $linhas

if ($falhas.Count -gt 0) {
    $tabela += ""
    $tabela += $falhas | ForEach-Object { "- Falha: $_" }
}

$texto = ($tabela -join "`n") + "`n"
Write-Output $texto
Set-Content -Path $Saida -Value $texto -Encoding utf8
if ($env:GITHUB_STEP_SUMMARY) {
    Add-Content -Path $env:GITHUB_STEP_SUMMARY -Value $texto -Encoding utf8
}

if ($falhas.Count -gt 0) { exit 1 }
