from django.core.management.base import BaseCommand

from main.models import Article, Category


class Command(BaseCommand):
    help = "Adds a few articles to an empty database"

    def handle(self, *args, **options):
        if Category.objects.exists():
            self.stdout.write("There is something already, nothing added")
            return
        news = Category.objects.create(name="Новости")
        notes = Category.objects.create(name="Заметки")
        Article.objects.create(title="Проект работает", slug="it-works", category=news, published=True, text="Эта статья лежит в базе данных. Измените её в админке: /admin/")
        Article.objects.create(title="С чего начать", slug="first-steps", category=notes, published=True, text="Модели — в main/models.py, страницы — в main/views.py и templates/.")
        Article.objects.create(title="Черновик", slug="draft", category=notes, text="Не опубликован: на сайте его не видно.")
        self.stdout.write("Added 3 articles")
