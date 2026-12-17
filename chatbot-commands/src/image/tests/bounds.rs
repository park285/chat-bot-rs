use chatbot_features::draw::Base;
use chatbot_features::media::{ImageSource, MAX_IMAGE_BYTES, MAX_MEDIA_COUNT};

use super::support::{Fake, Gallery, Harness, Served, USER, context, locked, source};
use crate::answer::ImagePreparation;
use crate::image::Origin;

const ASK: &str = "!질문 이 사진 뭐야?";
const DRAW: &str = "!그림 바꿔줘";
const SPECS: [&str; 8] = [
    "photo",
    "file",
    "multi:0/2",
    "multi:1/2",
    "multi:0/3",
    "url:https://example.test/a.png",
    "url:https://example.test/big.png",
    "url:https://example.test/empty.png",
];

struct Lcg(u64);

impl Lcg {
    fn next(&mut self, bound: usize) -> usize {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1);
        usize::try_from(self.0 >> 33).expect("index") % bound
    }
}

fn many(count: usize, name: &str) -> Vec<ImageSource> {
    (0..count)
        .map(|index| {
            ImageSource::url(&format!("https://example.test/{name}-{index}")).expect("url")
        })
        .collect()
}

#[tokio::test]
async fn oversized_source_sets_are_refused_before_any_fetch() {
    let harness = Harness::new().await;
    let sources = many(MAX_MEDIA_COUNT + 1, "x");
    assert!(
        harness
            .handle(&context(USER), ASK, Origin::Attached(&sources))
            .await
    );
    assert!(
        harness
            .handle(&context(USER), DRAW, Origin::Attached(&sources))
            .await
    );
    assert_eq!(harness.take_jobs().len(), 0);
    assert_eq!(locked(&harness.fake().downloads).len(), 0);
    assert_eq!(harness.replies(), ["bot.image.download_failed"; 2]);
    harness.close().await;
}

#[tokio::test]
async fn cumulative_limit_stops_fetching_after_the_budget_is_spent() {
    let fake = Fake::default();
    let sources = many(MAX_MEDIA_COUNT, "big");
    for source in &sources {
        let url = source.as_url().expect("url").to_owned();
        locked(&fake.served).insert(
            url,
            Served::Image(vec![b'x'; 11 << 20], "image/png".to_owned()),
        );
    }
    let harness = Harness::with(Gallery::images(1), fake).await;
    assert!(
        harness
            .handle(&context(USER), ASK, Origin::Attached(&sources))
            .await
    );
    harness.drain().await;
    let limits: Vec<usize> = locked(&harness.fake().downloads)
        .iter()
        .map(|(_, limit)| *limit)
        .collect();
    assert_eq!(limits, [MAX_IMAGE_BYTES, MAX_IMAGE_BYTES - (11 << 20)]);
    assert!(matches!(
        harness.asks()[0].prepared,
        ImagePreparation::Notice(_)
    ));
    harness.close().await;
}

fn generated(random: &mut Lcg) -> Vec<ImageSource> {
    let length = random.next(4);
    (0..length)
        .filter_map(|_| source(SPECS[random.next(SPECS.len())]))
        .collect()
}

fn served_fake() -> Fake {
    let fake = Fake::default();
    let mut served = locked(&fake.served);
    served.insert(
        "https://example.test/big.png".to_owned(),
        Served::Image(vec![b'x'; 11 << 20], "image/png".to_owned()),
    );
    served.insert(
        "https://example.test/empty.png".to_owned(),
        Served::Image(Vec::new(), "image/png".to_owned()),
    );
    drop(served);
    fake
}

fn assert_bounded(prepared: &ImagePreparation) {
    if let ImagePreparation::Ready(images) = prepared {
        let total: usize = images.iter().map(|image| image.data.len()).sum();
        assert!(!images.is_empty() && images.len() <= MAX_MEDIA_COUNT);
        assert!(images.iter().all(|image| !image.data.is_empty()));
        assert!(total <= MAX_IMAGE_BYTES);
    }
}

#[tokio::test]
async fn generated_source_sets_never_break_the_image_bounds() {
    let harness = Harness::with(Gallery::images(3), served_fake()).await;
    let mut random = Lcg(0x5eed);
    for _ in 0..300 {
        let sources = generated(&mut random);
        let text = if random.next(2) == 0 { ASK } else { DRAW };
        let before = locked(&harness.fake().downloads).len();
        assert!(
            harness
                .handle(&context(USER), text, Origin::Attached(&sources))
                .await
        );
        harness.drain().await;
        let fetched = locked(&harness.fake().downloads).len() - before;
        assert!(fetched <= sources.len());
        let drawn = locked(&harness.fake().draws).pop();
        if let Some((_, command)) = drawn {
            assert_eq!(sources.len(), 1);
            assert_eq!(command.base, Base::Upload(sources[0].clone()));
        }
        let asked = locked(&harness.fake().asks).pop();
        if let Some(asked) = asked {
            assert_bounded(&asked.prepared);
        }
    }
    harness.close().await;
}
