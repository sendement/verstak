from django.test import TestCase
from django.urls import reverse

from .models import Article, Category


class PagesTest(TestCase):
    @classmethod
    def setUpTestData(cls):
        news = Category.objects.create(name="Новости")
        cls.shown = Article.objects.create(title="Видна", slug="shown", category=news, text="…", published=True)
        cls.hidden = Article.objects.create(title="Черновик", slug="hidden", category=news, text="…")

    def test_home_shows_published_only(self):
        page = self.client.get(reverse("main:home"))
        self.assertContains(page, "Видна")
        self.assertNotContains(page, "Черновик")

    def test_article(self):
        self.assertContains(self.client.get(self.shown.get_absolute_url()), "Видна")
        self.assertEqual(self.client.get(self.hidden.get_absolute_url()).status_code, 404)

    def test_admin_opens(self):
        self.assertEqual(self.client.get(reverse("admin:login")).status_code, 200)
