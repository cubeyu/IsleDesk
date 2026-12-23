# screenbuf.psm1 —— 抓屏位图 → BGRA 字节缓冲（要真 GDI，只能在 Windows 上跑）
#
# 为什么单独成模块：`dock-probe.ps1` 与 `probe-hover.ps1` 各自抄了一份逐字相同的
# `Get-BgraBuffer`（19 行），`glass-ab.ps1` 的 `Measure-Image` 走的是同一条路。
# 三处一旦分叉，同一块屏幕会读出三种像素——和 pixscan 收 BMP 算式是同一类问题。
#
# 边界：本模块依赖 System.Drawing，Linux 上构造 Bitmap 会失败，所以这里没有单测
# （`pixscan_test.ps1` 只测纯逻辑那一半）。调用方负责先 `Add-Type -AssemblyName System.Drawing`。
# 只读：不改位图内容，锁位失败也一定 UnlockBits 再抛。

Set-StrictMode -Version Latest

function Get-BgraBuffer {
    param([Parameter(Mandatory)][System.Drawing.Bitmap]$Bitmap)
    $bits = [System.Drawing.Image]::GetPixelFormatSize($Bitmap.PixelFormat)
    if ($bits -ne 32) { throw "抓到的位图不是 32bpp（$($Bitmap.PixelFormat)），逐像素比会错位" }
    $rect = New-Object System.Drawing.Rectangle(0, 0, $Bitmap.Width, $Bitmap.Height)
    $data = $Bitmap.LockBits($rect, [System.Drawing.Imaging.ImageLockMode]::ReadOnly, $Bitmap.PixelFormat)
    try {
        $len = $data.Stride * $Bitmap.Height
        $buf = [byte[]]::new($len)
        [System.Runtime.InteropServices.Marshal]::Copy($data.Scan0, $buf, 0, $len)
        return [pscustomobject]@{ Bytes = $buf; Stride = $data.Stride; Width = $Bitmap.Width; Height = $Bitmap.Height }
    } finally {
        $Bitmap.UnlockBits($data)
    }
}

Export-ModuleMember -Function Get-BgraBuffer
