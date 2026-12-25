//! Page modules of the Rust desktop app.
pub mod dashboard;
pub mod prediction;
pub mod procurement;
pub mod reports;
pub mod sales;
pub mod settings;
pub mod stock;
pub mod weather;

use crate::ui::PageCtx;

pub struct Pages {
    pub dashboard: dashboard::DashboardPage,
    pub prediction: prediction::PredictionPage,
    pub sales: sales::SalesPage,
    pub weather: weather::WeatherPage,
    pub stock: stock::StockPage,
    pub procurement: procurement::ProcurementPage,
    pub reports: reports::ReportsPage,
    pub settings: settings::SettingsPage,
}

impl Pages {
    pub fn new() -> Self {
        Pages {
            dashboard: dashboard::DashboardPage::new(),
            prediction: prediction::PredictionPage::new(),
            sales: sales::SalesPage::new(),
            weather: weather::WeatherPage::new(),
            stock: stock::StockPage::new(),
            procurement: procurement::ProcurementPage::new(),
            reports: reports::ReportsPage::new(),
            settings: settings::SettingsPage::new(),
        }
    }

    pub fn ui(&mut self, page: &str, ui: &mut eframe::egui::Ui, cx: &mut PageCtx) {
        match page {
            "prediction" => self.prediction.ui(ui, cx),
            "sales" => self.sales.ui(ui, cx),
            "weather" => self.weather.ui(ui, cx),
            "stock" => self.stock.ui(ui, cx),
            "procurement" => self.procurement.ui(ui, cx),
            "reports" => self.reports.ui(ui, cx),
            "settings" => self.settings.ui(ui, cx),
            _ => self.dashboard.ui(ui, cx),
        }
    }
}
