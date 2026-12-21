using System.Windows;

namespace GpanoApp;

public partial class RuntimeSetupWindow : Window
{
    private readonly RuntimeManager _runtime;
    private CancellationTokenSource? _cts;
    private bool _closing;

    internal RuntimeSetupWindow(RuntimeManager runtime)
    {
        _runtime = runtime;
        InitializeComponent();
    }

    private async void Window_Loaded(object sender, RoutedEventArgs e)
    {
        await StartAsync();
    }

    private async Task StartAsync()
    {
        _cts?.Cancel();
        _cts?.Dispose();
        _cts = new CancellationTokenSource();
        var ct = _cts.Token;
        RetryButton.Visibility = Visibility.Collapsed;
        RetryButton.IsEnabled = false;
        CloseButton.IsEnabled = true;
        SetupProgress.IsIndeterminate = true;
        StatusText.Text = "Checking processing runtime…";
        DetailText.Text = "Runtime downloads are verified before use.";
        try
        {
            var progress = new Progress<RuntimeProgress>(report =>
            {
                if (_closing) return;
                StatusText.Text = report.Message;
                if (report.Percent is double percent)
                {
                    SetupProgress.IsIndeterminate = false;
                    SetupProgress.Value = percent;
                }
                else
                {
                    SetupProgress.IsIndeterminate = true;
                }
            });
            await Task.Run(() => _runtime.EnsureInstalledAsync(progress, ct), ct);
            if (!_closing) DialogResult = true;
        }
        catch (OperationCanceledException)
        {
        }
        catch (Exception ex)
        {
            if (_closing) return;
            SetupProgress.IsIndeterminate = false;
            SetupProgress.Value = 0;
            StatusText.Text = "Runtime setup failed";
            DetailText.Text = ex.Message;
            RetryButton.Visibility = Visibility.Visible;
            RetryButton.IsEnabled = true;
        }
    }

    private void Retry_Click(object sender, RoutedEventArgs e) => _ = StartAsync();

    private void Close_Click(object sender, RoutedEventArgs e)
    {
        _cts?.Cancel();
        Close();
    }

    private void Window_Closing(object? sender, System.ComponentModel.CancelEventArgs e)
    {
        _closing = true;
        _cts?.Cancel();
    }
}
