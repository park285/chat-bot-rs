use chatbot_platform::plaintext;

const TIME_LABEL_BYTES: usize = "00:00".len();

#[derive(Debug, Clone, PartialEq)]
pub struct StationTemp {
    pub name: String,
    pub temp: f64,
    pub last_update: String,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Report {
    pub stations: Vec<StationTemp>,
}

impl Report {
    pub fn average_temp(&self) -> f64 {
        if self.stations.is_empty() {
            return 0.0;
        }
        let (sum, count) = self
            .stations
            .iter()
            .fold((0.0, 0.0), |(sum, count), station| {
                (sum + station.temp, count + 1.0)
            });
        sum / count
    }

    pub fn format(&self, comment: Option<&str>) -> String {
        let stations = self
            .stations
            .chunks(2)
            .map(|pair| {
                pair.iter()
                    .map(|station| format!("{} {:.1}°C", station.name, station.temp))
                    .collect::<Vec<_>>()
                    .join(" / ")
            })
            .collect::<Vec<_>>()
            .join("\n");
        let mut text = String::from("[한강 수온]\n");
        text.push_str(&stations);
        if let Some(label) = self.time_label() {
            for part in ["\n(", &label, " 기준)"] {
                text.push_str(part);
            }
        }
        if let Some(comment) = comment.filter(|comment| !comment.is_empty()) {
            for part in ["\n\n\"", comment, "\""] {
                text.push_str(part);
            }
        }
        text
    }

    fn time_label(&self) -> Option<String> {
        let candidate = self
            .stations
            .first()?
            .last_update
            .split_whitespace()
            .last()?;
        candidate
            .as_bytes()
            .get(..TIME_LABEL_BYTES)
            .map(plaintext::lossy_string)
    }
}
